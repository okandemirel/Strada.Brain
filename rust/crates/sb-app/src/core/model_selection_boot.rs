//! Boot wiring of model selection: the roster, what it and the served lists tell the providers
//! about request shapes, the probe scheduler, the verdicts and the dashboard view.

use std::cell::Cell;
use std::rc::Rc;

use sb_budget::budget::budget_types::BudgetSource;
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_config::config::config_types::Config;
use sb_config::config::model_selection_settings::ModelSelectionMode;
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    RoutingDecision, RoutingPreset, RoutingWeights,
};
use sb_js::json::Value;
use sb_kernel::agent_core::routing::provider_router::ProviderRouter;
use sb_kernel::agent_core::routing::routing_presets::routing_preset;
use sb_log::Meta;
use sb_log::logger::Logger;
use sb_providers::agents::providers::model_intelligence::ModelIntelligenceService;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_model_catalog::{
    ProviderModelCatalog, RefreshOptions,
};
use sb_providers::agents::providers::selection::chain_model_failure::{
    install_model_benches, roster_benches,
};
use sb_providers::agents::providers::selection::model_chooser::{ChooserDeps, RosterChooser};
use sb_providers::agents::providers::selection::model_facts::feed_model_id;
use sb_providers::agents::providers::selection::model_roster::ModelRosterStore;
use sb_providers::agents::providers::selection::model_selector::{
    ModelSelector, install_model_selector,
};
use sb_providers::agents::providers::selection::model_shape::{
    ModelShapeFacts, install_probed_shape, install_served_limits, stated_facts,
};
use sb_providers::agents::providers::selection::model_verdicts::{
    ModelVerdicts, install_model_verdicts,
};
use sb_providers::agents::providers::selection::owner_limits::PriceOf;
use sb_providers::agents::providers::selection::probe_scheduler::{
    CanSpend, ProbeScheduler, ProbeSchedulerDeps, ServedCatalog,
};
use sb_providers::agents::providers::selection::probe_seats::ProbeSeats;
use sb_providers::agents::providers::selection::roster_view::{install_roster_view, with_records};
use sb_providers::agents::providers::selection::seat_price::seat_price;
use sb_rt::{date_now, start};
use sb_sqlite::Db;

use crate::core::bootstrap_stages::bootstrap_stages_types::ServedModels;

/// The served catalog as selection uses it.
pub trait SelectionCatalog: ServedCatalog {
    /// `void catalog.refresh({ seat })`.
    fn refresh_seat(self: Rc<Self>, seat: String);
}

impl SelectionCatalog for ProviderModelCatalog {
    fn refresh_seat(self: Rc<Self>, seat: String) {
        drop(start(async move {
            ProviderModelCatalog::refresh(
                self,
                RefreshOptions {
                    only_due: false,
                    seat: Some(&seat),
                },
            )
            .await;
        }));
    }
}

/// The router: its preset weighs two measured candidates, its view shows a substitution.
pub trait SelectionRouter {
    fn weights(&self) -> RoutingWeights;
    fn record(&self, decision: RoutingDecision);
}

impl SelectionRouter for ProviderRouter {
    fn weights(&self) -> RoutingWeights {
        self.get_weights()
    }
    fn record(&self, decision: RoutingDecision) {
        self.record_decision(decision);
    }
}

/// The served catalog and the seats.
pub struct SelectionServed {
    pub catalog: Rc<dyn SelectionCatalog>,
    pub seats: Rc<dyn ProbeSeats>,
}

impl From<&ServedModels> for SelectionServed {
    fn from(served: &ServedModels) -> Self {
        SelectionServed {
            catalog: served.catalog.clone(),
            seats: served.seats.clone(),
        }
    }
}

/// `budget.canSpend(estimate, "daemon")`.
pub fn budget_gate(budget: Rc<UnifiedBudgetManager>) -> CanSpend {
    Rc::new(move |cost| {
        budget
            .can_spend(cost, BudgetSource::Daemon, None, Default::default())
            .map_err(|error| AppError::new(error.to_string()))
    })
}

/// `modelIntelligence.getSeatPrice`.
pub fn intelligence_price(intelligence: Rc<ModelIntelligenceService>) -> PriceOf {
    Rc::new(move |seat, model| intelligence.get_seat_price(seat, model))
}

pub struct ModelSelectionParams {
    pub config: Rc<Config>,
    /// From provider initialization.
    pub served: Option<SelectionServed>,
    /// Without it no paid model is probed.
    pub budget: Option<CanSpend>,
    /// The feeds' prices. Without them only what is free by rule has a price.
    pub price: Option<PriceOf>,
    pub logger: &'static Logger,
    pub router: Option<Rc<dyn SelectionRouter>>,
    /// The database thread of the roster.
    pub db: Db,
    pub health: ProviderHealthRegistry,
}

/// What shutdown must stop.
pub struct ModelSelection {
    scheduler: Rc<ProbeScheduler>,
    uninstall: Vec<Box<dyn Fn()>>,
    roster: Rc<ModelRosterStore>,
    stopped: Cell<bool>,
}

impl ModelSelection {
    pub fn stop(&self) {
        if self.stopped.replace(true) {
            return;
        }
        self.scheduler.stop();
        for remove in &self.uninstall {
            remove();
        }
        self.roster.close();
    }
}

/// `None` when there is nothing to wire or the roster cannot be opened.
pub fn start_model_selection(params: ModelSelectionParams) -> Option<ModelSelection> {
    let ModelSelectionParams {
        config,
        served,
        budget,
        price,
        logger,
        router,
        db,
        health,
    } = params;
    let settings = config.model_selection.clone();
    let SelectionServed { catalog, seats } = served?;

    let path = sb_js::path::join(&[
        sb_js::path::dirname(&config.model_intelligence.db_path).as_str(),
        "model-roster.db",
    ]);
    let roster = match ModelRosterStore::new(db, &path) {
        Ok(roster) => Rc::new(roster),
        Err(error) => {
            let meta: Meta = [("error", Value::from(error.message.as_str()))]
                .into_iter()
                .collect();
            let _ = logger.warn(
                "Model selection is off: the roster cannot be opened",
                Some(meta),
            );
            return None;
        }
    };

    let price: PriceOf = price
        .unwrap_or_else(|| Rc::new(|seat, model| seat_price(seat, model, &|_, _| None, &|_| None)));
    let mut configured_specs: Vec<String> = config
        .delegation
        .tiers
        .iter()
        .map(|(_, spec)| spec.clone())
        .collect();
    if let Some(writer) = &config.campaign.acceptance_writer
        && let Some(model) = writer.model.as_deref().filter(|model| !model.is_empty())
    {
        configured_specs.push(format!("{}:{model}", writer.provider));
    }
    let scheduler = ProbeScheduler::new(ProbeSchedulerDeps {
        catalog: catalog.clone(),
        roster: roster.clone(),
        settings: settings.clone(),
        seats: seats.clone(),
        configured_specs,
        price: price.clone(),
        release_date: Some(Box::new(|seat, model| {
            stated_facts(seat, model).and_then(|facts| facts.release_date)
        })),
        budget,
        now: Rc::new(date_now),
    });

    let stale = catalog.clone();
    let benches = install_model_benches(roster_benches(
        roster.clone(),
        Box::new(date_now),
        Box::new(move |seat| {
            stale.clone().refresh_seat(seat.to_owned());
            Ok(())
        }),
    ));
    // Kept with selection off too: a verdict is a measurement, not a choice.
    let listed_seats = seats.clone();
    let verdicts = Rc::new(ModelVerdicts::new(
        roster.clone(),
        Box::new(move |seat| listed_seats.list().iter().any(|entry| entry.seat == seat)),
        Rc::new(date_now),
    ));
    let viewed = (scheduler.clone(), verdicts.clone());
    let limits_of = catalog.clone();
    let mut uninstall = vec![
        benches,
        install_model_verdicts(verdicts.clone()),
        install_roster_view(Rc::new(move || {
            let view = viewed.0.view()?;
            Ok(with_records(view, viewed.1.records()?))
        })),
        // A shape fact, not a choice: it holds with selection off too.
        install_served_limits(Rc::new(move |seat, model| {
            let feed = feed_model_id(seat, model);
            limits_of
                .get_provider_models(seat)
                .into_iter()
                .find(|entry| entry.id == feed || entry.id == model)
                .map(|entry| ModelShapeFacts {
                    context_window: entry.context_window,
                    max_output_tokens: entry.max_output,
                    supports_vision: None,
                    reasoning_efforts: None,
                    release_date: None,
                    structured_output: None,
                })
        })),
    ];

    let ceiling = scheduler.ceiling();
    let mode = settings.mode;
    let strings = |items: Vec<String>| Value::Array(items.into_iter().map(Value::from).collect());
    let meta: Meta = [
        ("mode", Value::from(mode.as_str())),
        ("priceCeiling", ceiling.value.into()),
        ("ceilingFrom", ceiling.from.as_str().into()),
        ("probesPerDay", settings.probes_per_day.into()),
        (
            "pins",
            strings(
                settings
                    .pins
                    .iter()
                    .map(|pin| format!("{}:{}", pin.seat, pin.model))
                    .collect(),
            ),
        ),
        ("exclude", strings(settings.exclude.clone())),
        ("undoModelPin", "/model reset".into()),
    ]
    .into_iter()
    .collect();
    let _ = logger.info("Model selection", Some(meta));

    if mode == ModelSelectionMode::Auto {
        let asked = roster.clone();
        let refused = roster.clone();
        uninstall.push(install_probed_shape(
            Rc::new(move |seat, model| asked.response_format(seat, model)),
            Rc::new(move |seat, model| {
                // The roster write is the only thing this can fail at.
                let _ = refused.set_response_format(seat, model, false);
            }),
        ));
        scheduler.start(None);
        let served_of = catalog.clone();
        let records = verdicts.clone();
        let price_of = price.clone();
        let weighed = router.clone();
        let chooser = RosterChooser::new(ChooserDeps {
            limits: scheduler.limits.clone(),
            seats: seats.clone(),
            served: Box::new(move |seat| served_of.get_provider_models(seat)),
            roster: roster.clone(),
            records: Box::new(move || records.records()),
            price: price_of,
            facts: Box::new(stated_facts),
            available: Box::new(move |seat| health.is_available(seat)),
            weights: Box::new(move || match &weighed {
                Some(router) => router.weights(),
                None => routing_preset(RoutingPreset::Balanced),
            }),
            now: Box::new(date_now),
        });
        uninstall.push(install_model_selector(Rc::new(ModelSelector::new(
            Rc::new(chooser),
            Box::new(move |decision| {
                if let Some(router) = &router {
                    router.record(decision);
                }
                Ok(())
            }),
            Rc::new(date_now),
        ))));
    }

    Some(ModelSelection {
        scheduler,
        uninstall,
        roster,
        stopped: Cell::new(false),
    })
}
