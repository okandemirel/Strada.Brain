//! `agents/providers/selection/held-limits.test.ts` and `routing-view.test.ts`: what W3-PRV4
//! left to this unit, for they need the router and its presets.
#![allow(clippy::unwrap_used)]

mod w5_krn2_router_common;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use sb_config::config::model_selection_settings::{ModelSelectionConfig, ModelSelectionMode};
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{RoutingPreset, TaskType};
use sb_contracts::agents::providers::provider_core_interface::ServedModel;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_kernel::agent_core::routing::provider_router::{
    AvailableProvider, ProviderManagerRef, ProviderRouter, ProviderRouterOptions,
};
use sb_kernel::agent_core::routing::routing_presets::routing_preset;
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_registry::ProbeProvider;
use sb_providers::agents::providers::selection::conversation_hold::{
    SelectionRun, with_selection_conversation,
};
use sb_providers::agents::providers::selection::model_chooser::*;
use sb_providers::agents::providers::selection::model_roster::{ModelRosterStore, ProbeVerdict};
use sb_providers::agents::providers::selection::model_selector::*;
use sb_providers::agents::providers::selection::model_verdicts::{ModelRecord, record_of};
use sb_providers::agents::providers::selection::owner_limits::{
    OwnerLimits, OwnerLimitsDeps, PriceOf,
};
use sb_providers::agents::providers::selection::probe_seats::{ConfiguredSeat, ProbeSeats};
use sb_values::common::cost_model::ModelRates;

fn owned(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

#[derive(Default)]
struct Seats(RefCell<Vec<(String, String)>>);

impl ProbeSeats for Seats {
    fn list(&self) -> Vec<ConfiguredSeat> {
        self.0
            .borrow()
            .iter()
            .map(|(seat, model)| ConfiguredSeat {
                seat: seat.clone(),
                configured_model: model.clone(),
            })
            .collect()
    }

    fn sends_schema(&self, _: &str) -> bool {
        true
    }

    fn create(&self, _: &str, _: &str) -> Option<ProbeProvider> {
        None
    }
}

fn roster() -> Rc<ModelRosterStore> {
    Rc::new(ModelRosterStore::new(sb_sqlite::Db::spawn().unwrap(), ":memory:").unwrap())
}

struct World {
    seats: Rc<Seats>,
    roster: RefCell<Rc<ModelRosterStore>>,
    listed: Rc<RefCell<HashMap<String, Vec<String>>>>,
    prices: Rc<RefCell<HashMap<String, f64>>>,
    down: Rc<RefCell<HashSet<String>>>,
    records: Rc<RefCell<Vec<ModelRecord>>>,
}

impl World {
    fn new() -> Self {
        let seats = Rc::new(Seats::default());
        *seats.0.borrow_mut() = vec![
            ("alpha".to_owned(), "base-free".to_owned()),
            ("beta".to_owned(), "harbor-chat".to_owned()),
        ];
        let world = Self {
            seats,
            roster: RefCell::new(roster()),
            listed: Rc::default(),
            prices: Rc::default(),
            down: Rc::default(),
            records: Rc::default(),
        };
        world.relist("alpha", &["base-free"]);
        world.relist("beta", &["harbor-chat"]);
        for (model, price) in [
            ("base-free", 0.0),
            ("harbor-chat", 1.75),
            ("harbor-next", 1.75),
        ] {
            world.price(model, price);
        }
        world
    }

    fn roster(&self) -> Rc<ModelRosterStore> {
        self.roster.borrow().clone()
    }

    fn price(&self, model: &str, value: f64) {
        self.prices.borrow_mut().insert(model.to_owned(), value);
    }

    fn down(&self, seat: &str) {
        self.down.borrow_mut().insert(seat.to_owned());
    }

    /// What the account answers with now, as the scheduler takes it into the roster.
    fn relist(&self, seat: &str, models: &[&str]) {
        let models = owned(models);
        self.listed
            .borrow_mut()
            .insert(seat.to_owned(), models.clone());
        self.roster().sync(seat, &models, 1.0).unwrap();
    }

    fn passed(&self, seat: &str, model: &str) {
        let mut models = self.listed.borrow()[seat].clone();
        models.push(model.to_owned());
        self.listed
            .borrow_mut()
            .insert(seat.to_owned(), models.clone());
        self.roster().sync(seat, &models, 1.0).unwrap();
        let verdict = ProbeVerdict::Passed {
            response_format: None,
        };
        self.roster().record(seat, model, &verdict, 1.0).unwrap();
    }

    fn proven(&self, seat: &str, model: &str, wins: usize, n: usize) {
        let verdicts = record_of((0..n).map(|i| i < wins));
        self.records.borrow_mut().push(ModelRecord {
            seat: seat.to_owned(),
            model: model.to_owned(),
            kinds: vec![("implementation".to_owned(), verdicts)],
            pooled: verdicts,
        });
    }

    fn chooser(&self) -> Rc<RosterChooser> {
        let prices = self.prices.clone();
        let price: PriceOf = Rc::new(move |_, model| {
            prices.borrow().get(model).map(|&value| ModelRates {
                input: value,
                output: value,
            })
        });
        let limits = OwnerLimits::new(OwnerLimitsDeps {
            settings: ModelSelectionConfig {
                mode: ModelSelectionMode::Auto,
                pins: Vec::new(),
                exclude: Vec::new(),
                price_ceiling: None,
                probes_per_day: 3.0,
            },
            seats: self.seats.clone(),
            configured_specs: Vec::new(),
            price: price.clone(),
        });
        let (listed, records, down) =
            (self.listed.clone(), self.records.clone(), self.down.clone());
        Rc::new(RosterChooser::new(ChooserDeps {
            limits: Rc::new(limits),
            seats: self.seats.clone(),
            served: Box::new(move |seat| {
                listed
                    .borrow()
                    .get(seat)
                    .into_iter()
                    .flatten()
                    .map(|id| ServedModel {
                        id: id.clone(),
                        r#type: None,
                        created_at: None,
                        context_window: None,
                        max_output: None,
                        status: None,
                    })
                    .collect()
            }),
            roster: self.roster(),
            records: Box::new(move || Ok(records.borrow().clone())),
            price,
            facts: Box::new(|_, _| None),
            available: Box::new(move |seat| !down.borrow().contains(seat)),
            weights: Box::new(|| routing_preset(RoutingPreset::Balanced)),
            now: Box::new(|| 2.0),
        }))
    }

    fn selector(&self) -> ModelSelector {
        ModelSelector::new(self.chooser(), Box::new(|_| Ok(())), Rc::new(|| 2.0))
    }
}

struct Providers;

impl PickedProviders for Providers {
    fn can_build_picked(&self) -> bool {
        true
    }

    fn build_picked_provider(
        &self,
        _: &ModelPick,
        _: &SeatModel,
        _: Option<&[String]>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(None)
    }
}

fn request(kind: WorkloadType, seat: &str, model: &str) -> SubstitutionRequest {
    let mut request = SubstitutionRequest::new(kind, seat);
    request.model = Some(model.to_owned());
    request
}

fn chat(selector: &ModelSelector, seat: &str, model: &str) -> Option<String> {
    let run = SelectionRun {
        chat_id: "owner".to_owned(),
        ..SelectionRun::default()
    };
    with_selection_conversation(run, || {
        selector
            .substitute(
                &Providers,
                &request(WorkloadType::Implementation, seat, model),
            )
            .unwrap()
            .map(|s| format!("{}:{}", s.pick.seat, s.pick.model))
    })
}

fn some(text: &str) -> Option<String> {
    Some(text.to_owned())
}

// ── a held choice ───────────────────────────────────────────────────────────

/// A paid pick made while the free seat was down.
fn held() -> (World, ModelSelector) {
    let world = World::new();
    world.passed("beta", "harbor-next");
    world.proven("beta", "harbor-next", 9, 9);
    world.down("alpha");
    let chosen = world.selector();
    assert_eq!(
        chat(&chosen, "beta", "harbor-chat"),
        some("beta:harbor-next")
    );
    (world, chosen)
}

#[test]
fn is_kept_while_the_limits_still_allow_it() {
    let (_world, chosen) = held();
    assert_eq!(
        chat(&chosen, "beta", "harbor-chat"),
        some("beta:harbor-next")
    );
}

#[test]
fn ends_when_the_free_seat_is_back() {
    let (world, chosen) = held();
    world.down.borrow_mut().clear();
    assert_eq!(chat(&chosen, "alpha", "base-free"), None);
}

#[test]
fn outlives_a_cooldown_of_its_seat() {
    let (world, chosen) = held();
    world.down("beta");
    assert_eq!(
        chat(&chosen, "beta", "harbor-chat"),
        some("beta:harbor-next")
    );
    world.down.borrow_mut().remove("beta");
    assert_eq!(
        chat(&chosen, "beta", "harbor-chat"),
        some("beta:harbor-next")
    );
}

#[test]
fn ends_when_its_price_goes_above_the_ceiling() {
    let (world, chosen) = held();
    world.price("harbor-next", 500.0);
    assert_eq!(chat(&chosen, "beta", "harbor-chat"), None);
}

#[test]
fn ends_when_the_account_stops_listing_it() {
    let (world, chosen) = held();
    world.relist("beta", &["harbor-chat"]);
    assert_eq!(chat(&chosen, "beta", "harbor-chat"), None);
}

#[test]
fn of_no_change_ends_when_the_current_model_leaves_the_account_s_list() {
    let world = World::new();
    world.passed("beta", "harbor-next");
    world.down("alpha");
    let chosen = world.selector();
    assert_eq!(chat(&chosen, "beta", "harbor-chat"), None);
    world.relist("beta", &["harbor-next"]);
    assert_eq!(
        chat(&chosen, "beta", "harbor-chat"),
        some("beta:harbor-next")
    );
}

// ── a current model the account no longer serves ────────────────────────────

fn picked_for(world: &World, baseline: (&str, &str), tier: Option<Tier>) -> Option<ModelPick> {
    world
        .chooser()
        .choose(&ChoiceRequest {
            kind: WorkloadType::Implementation,
            role: ChoiceRole::Worker,
            baseline: SeatModel {
                seat: baseline.0.to_owned(),
                model: baseline.1.to_owned(),
            },
            failed: None,
            allows: None,
            tier,
            vision: None,
        })
        .unwrap()
}

fn picked(world: &World) -> Option<ModelPick> {
    picked_for(world, ("beta", "harbor-chat"), None)
}

#[test]
fn is_left_for_a_passed_model_with_no_record() {
    let world = World::new();
    world.passed("beta", "harbor-next");
    world.down("alpha");
    assert_eq!(picked(&world), None);
    world.relist("beta", &["harbor-next"]);
    let pick = picked(&world).unwrap();
    assert_eq!(pick.model, "harbor-next");
    assert!(
        pick.why.contains("no longer on the seat's list"),
        "{}",
        pick.why
    );
}

#[test]
fn is_left_for_a_dearer_model_on_a_cheap_tier_rather_than_asked_again() {
    let world = World::new();
    world.price("harbor-chat", 1.0);
    world.price("harbor-next", 1.5);
    world
        .seats
        .0
        .borrow_mut()
        .push(("gamma".to_owned(), "dear".to_owned()));
    world
        .listed
        .borrow_mut()
        .insert("gamma".to_owned(), Vec::new());
    world.price("dear", 9.0);
    world.passed("beta", "harbor-next");
    world.down("alpha");
    world.down("gamma");
    world.relist("beta", &["harbor-next"]);
    let pick = picked_for(&world, ("beta", "harbor-chat"), Some(Tier::Cheap));
    assert_eq!(pick.unwrap().model, "harbor-next");
}

#[test]
fn is_left_for_a_listed_model_never_for_one_measured_weak_while_another_is_there() {
    let world = World::new();
    world.passed("beta", "harbor-next");
    world.passed("beta", "harbor-weak");
    world.price("harbor-weak", 1.0);
    world.proven("beta", "harbor-weak", 0, 6);
    world.down("alpha");
    world.relist("beta", &["harbor-next", "harbor-weak"]);
    assert_eq!(picked(&world).unwrap().model, "harbor-next");
}

#[test]
fn is_not_one_the_list_never_named_as_with_an_alias_of_a_dated_id() {
    let world = World::new();
    world.passed("beta", "harbor-next");
    world.relist("beta", &["harbor-chat-0801", "harbor-next"]);
    world.down("alpha");
    assert!(picked(&world).is_some());
    world.roster().close();
    *world.roster.borrow_mut() = roster();
    world.relist("beta", &["harbor-chat-0801"]);
    world.passed("beta", "harbor-next");
    assert_eq!(picked(&world), None);
}

#[test]
fn does_not_count_as_a_live_free_seat() {
    let world = World::new();
    world.passed("beta", "harbor-next");
    world.relist("alpha", &["other-free"]);
    assert!(picked_for(&world, ("alpha", "base-free"), None).is_some());
}

// ── the routing view ────────────────────────────────────────────────────────

struct NoProviders;

impl ProviderManagerRef for NoProviders {
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(Vec::new())
    }
}

struct FixedChooser;

impl ModelChooser for FixedChooser {
    fn choose(&self, _: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        Ok(Some(ModelPick {
            seat: "opencode".to_owned(),
            model: "new-model".to_owned(),
            newcomer: true,
            account_listed_model: true,
            why: "strong on planning".to_owned(),
            label: None,
            n: None,
            price: None,
        }))
    }

    fn trial(&self, _: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        Ok(None)
    }

    fn standing(
        &self,
        _: WorkloadType,
        _: ChoiceRole,
        _: &SeatModel,
    ) -> Result<Standing, AppError> {
        Ok(Standing {
            label: "strong".to_owned(),
            n: 9.0,
            price: Some(1.0),
        })
    }

    fn stands(&self, _: Option<&ModelPick>, _: &SeatModel) -> Result<bool, AppError> {
        Ok(true)
    }
}

#[test]
fn lists_a_choice_made_with_no_task_in_every_chat_s_view_and_a_chat_s_own_only_in_its_view() {
    let router = Rc::new(ProviderRouter::new(
        Rc::new(NoProviders),
        RoutingPreset::Balanced,
        ProviderRouterOptions::default(),
    ));
    let recording = router.clone();
    let uninstall = install_model_selector(Rc::new(ModelSelector::new(
        Rc::new(FixedChooser),
        Box::new(move |decision| {
            recording.record_decision(decision);
            Ok(())
        }),
        Rc::new(|| 1.0),
    )));

    for (kind, identity) in [
        (WorkloadType::Planning, ""),
        (WorkloadType::Debugging, "someone-else"),
    ] {
        let mut ask = request(kind, "opencode", "own-model");
        ask.held = Some(false);
        ask.identity_key = Some(identity.to_owned());
        substitute_model(&Providers, &ask);
    }
    uninstall();

    let view = router.get_recent_decisions(10.0, Some("owner"));
    let seen: Vec<(Option<&str>, TaskType)> = view
        .iter()
        .map(|d| (d.model.as_deref(), d.task.r#type))
        .collect();
    assert_eq!(seen, [(Some("new-model"), TaskType::Planning)]);
    assert!(
        view[0].reason.contains("instead of opencode:own-model"),
        "{}",
        view[0].reason
    );
    let other: Vec<TaskType> = router
        .get_recent_decisions(10.0, Some("someone-else"))
        .iter()
        .map(|d| d.task.r#type)
        .collect();
    assert_eq!(other, [TaskType::Planning, TaskType::Debugging]);
}
