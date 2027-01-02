//! `selection/probe-scheduler.test.ts`. `DaemonStorage` (a later unit) is stood in by the storage
//! `sb-budget`'s own tests use; the budget manager over it is the real one.
#![allow(clippy::unwrap_used, clippy::float_cmp)]

mod common;
#[path = "../../sb-budget/tests/common/daemon_storage.rs"]
#[allow(dead_code, clippy::all, clippy::pedantic)]
mod daemon_storage;
#[path = "common/w3_prv4_selection.rs"]
mod selection;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::rc::Rc;

use sb_budget::budget::budget_config_store::{BudgetConfigUpdate, SubLimitsUpdate};
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_budget::budget::events::{BudgetEvent, BudgetEventBus};
use sb_budget::budget::owner::BudgetProcessOptions;
use sb_budget::budget::policy::BudgetGateOptions;
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_config::config::model_selection_settings::{
    ModelPin, ModelSelectionConfig, ModelSelectionMode,
};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ServedModel, StopReason,
    TokenUsage, ToolCall, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_providers::agents::providers::provider_registry::ProbeProvider;
use sb_providers::agents::providers::selection::model_roster::{
    DAY_MS, ModelRoster as _, ModelRosterStore, RosterRow,
};
use sb_providers::agents::providers::selection::owner_limits::CeilingFrom;
use sb_providers::agents::providers::selection::probe_scheduler::*;
use sb_providers::agents::providers::selection::probe_seats::{ConfiguredSeat, ProbeSeats};
use sb_providers::agents::providers::selection::roster_view::RosterCandidate;
use sb_replay::TempDir;
use sb_values::common::cost_model::ModelRates;
use selection::*;

fn isolated<F: Future<Output = ()>>(test: impl FnOnce() -> F + Send + 'static) {
    common::isolated(|| {
        logger();
        test()
    });
}

#[derive(Clone, Copy, PartialEq)]
enum Behaviour {
    Passes,
    RateLimited,
    CutOff,
}

fn reply(text: &str) -> ProviderResponse {
    ProviderResponse {
        text: JsString::from(text),
        tool_calls: Vec::new(),
        stop_reason: StopReason::EndTurn,
        usage: Some(TokenUsage {
            input_tokens: 1.0,
            output_tokens: 1.0,
            total_tokens: 2.0,
            ..TokenUsage::default()
        }),
        served_by: None,
        meta: None,
        auxiliary_usage: None,
    }
}

/// A provider object that answers the probe's five calls in order.
struct Fake {
    behaviour: Behaviour,
    answers: RefCell<VecDeque<ProviderResponse>>,
}

fn fake_provider(behaviour: Behaviour) -> Rc<Fake> {
    let parsed = json::parse(PROBE_ARGUMENTS).unwrap();
    let Value::Object(ref object) = parsed else {
        panic!("not an object")
    };
    let call = ProviderResponse {
        tool_calls: vec![ToolCall {
            id: "1".into(),
            name: "record_greenhouse_reading".to_owned().into(),
            input: object.clone().into(),
            provider_metadata: None,
        }],
        stop_reason: StopReason::ToolUse,
        ..reply("")
    };
    Rc::new(Fake {
        behaviour,
        answers: RefCell::new(VecDeque::from([
            reply("ready"),
            call,
            reply("Recorded."),
            reply(PROBE_SUMMARY),
            reply(PROBE_CSHARP),
        ])),
    })
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Fake {
    fn name(&self) -> String {
        "fake".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 8_192.0,
            structured_output: Some(true),
            ..ProviderCapabilities::default()
        }
    }

    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        match self.behaviour {
            Behaviour::RateLimited => Err(AppError::new("fake API error 429: rate limit reached")),
            Behaviour::CutOff => Ok(ProviderResponse {
                stop_reason: StopReason::MaxTokens,
                ..reply("so")
            }),
            Behaviour::Passes => Ok(self.answers.borrow_mut().pop_front().unwrap()),
        }
    }
}

type Lists = Vec<(&'static str, Vec<ServedModel>)>;

struct Catalog(Lists);

impl ServedCatalog for Catalog {
    fn get_provider_models(&self, provider: &str) -> Vec<ServedModel> {
        self.0
            .iter()
            .find(|(seat, _)| *seat == provider)
            .map(|(_, models)| models.clone())
            .unwrap_or_default()
    }

    fn on_refresh(&self, _: Rc<dyn Fn()>) -> Box<dyn Fn()> {
        Box::new(|| {})
    }
}

struct Seated {
    seats: Vec<&'static str>,
    behaviour: Rc<dyn Fn(&str) -> Behaviour>,
    probed: Rc<RefCell<Vec<String>>>,
}

impl ProbeSeats for Seated {
    fn list(&self) -> Vec<ConfiguredSeat> {
        self.seats
            .iter()
            .map(|seat| ConfiguredSeat {
                seat: (*seat).to_owned(),
                configured_model: match *seat {
                    "beta" => "other-incumbent",
                    _ => "incumbent",
                }
                .to_owned(),
            })
            .collect()
    }

    fn sends_schema(&self, _: &str) -> bool {
        true
    }

    fn create(&self, _: &str, model: &str) -> Option<ProbeProvider> {
        self.probed.borrow_mut().push(model.to_owned());
        Some(ProbeProvider {
            provider: fake_provider((self.behaviour)(model)),
            cell: None,
        })
    }
}

enum Budget {
    Open,
    Absent,
    Gate(CanSpend),
}

struct Setup {
    lists: Lists,
    behaviour: Rc<dyn Fn(&str) -> Behaviour>,
    pins: Vec<(&'static str, &'static str)>,
    exclude: Vec<&'static str>,
    ceiling: Option<f64>,
    probes_per_day: f64,
    budget: Budget,
    /// The owner runs a free model himself, so found ones may be probed.
    specs: Vec<&'static str>,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            lists: Vec::new(),
            behaviour: Rc::new(|_| Behaviour::Passes),
            pins: Vec::new(),
            exclude: Vec::new(),
            ceiling: None,
            probes_per_day: 3.0,
            budget: Budget::Open,
            specs: vec!["alpha:own-free", "beta:own-free"],
        }
    }
}

fn listing(lists: Lists) -> Setup {
    Setup {
        lists,
        ..Setup::default()
    }
}

/// $ per million, both directions; a "-free" id is 0, "unpriced" is unknown.
fn price_of(model: &str) -> Option<f64> {
    if model.ends_with("-free") {
        return Some(0.0);
    }
    match model {
        "incumbent" => Some(4.0),
        "other-incumbent" | "cheap" | "newer" | "older" => Some(1.0),
        "dear" => Some(9.0),
        "tier-model" => Some(20.0),
        "paid-new" => Some(2.0),
        _ => None,
    }
}

struct Built {
    scheduler: Rc<ProbeScheduler>,
    roster: Rc<ModelRosterStore>,
    probed: Rc<RefCell<Vec<String>>>,
    now: Rc<Cell<f64>>,
}

impl Built {
    async fn run_once(&self) {
        self.scheduler.run_once().await;
    }

    fn advance(&self, ms: f64) {
        self.now.set(self.now.get() + ms);
    }

    fn probed(&self) -> Vec<String> {
        self.probed.borrow().clone()
    }

    fn row(&self, seat: &str, model: &str) -> RosterRow {
        self.roster.get(seat, model).unwrap()
    }
}

fn setup(with: Setup) -> Built {
    let now = Rc::new(Cell::new(10.0 * DAY_MS));
    let probed: Rc<RefCell<Vec<String>>> = Rc::default();
    let roster = roster();
    let clock = now.clone();
    let scheduler = ProbeScheduler::new(ProbeSchedulerDeps {
        seats: Rc::new(Seated {
            seats: with.lists.iter().map(|(seat, _)| *seat).collect(),
            behaviour: with.behaviour,
            probed: probed.clone(),
        }),
        catalog: Rc::new(Catalog(with.lists)),
        roster: roster.clone(),
        settings: ModelSelectionConfig {
            mode: ModelSelectionMode::Auto,
            pins: with
                .pins
                .iter()
                .map(|(seat, model)| ModelPin {
                    seat: (*seat).to_owned(),
                    model: (*model).to_owned(),
                })
                .collect(),
            exclude: with.exclude.iter().map(|e| (*e).to_owned()).collect(),
            price_ceiling: with.ceiling,
            probes_per_day: with.probes_per_day,
        },
        configured_specs: with.specs.iter().map(|s| (*s).to_owned()).collect(),
        price: Rc::new(|_, model| {
            price_of(model).map(|price| ModelRates {
                input: price,
                output: price,
            })
        }),
        release_date: None,
        budget: match with.budget {
            Budget::Open => Some(Rc::new(|_| Ok(true))),
            Budget::Absent => None,
            Budget::Gate(gate) => Some(gate),
        },
        now: Rc::new(move || clock.get()),
    });
    Built {
        scheduler,
        roster,
        probed,
        now,
    }
}

fn served(id: &str) -> ServedModel {
    ServedModel {
        id: id.to_owned(),
        r#type: None,
        created_at: None,
        context_window: None,
        max_output: None,
        status: None,
    }
}

fn models(ids: &[&str]) -> Vec<ServedModel> {
    ids.iter().map(|id| served(id)).collect()
}

// ── who is probed ───────────────────────────────────────────────────────────

#[test]
fn probes_only_models_inside_the_owners_limits_and_says_why_not_for_the_rest() {
    isolated(|| async {
        let mut listed = models(&[
            "incumbent",
            "cheap",
            "dear",
            "unpriced",
            "banned-free",
            "tts-1-free",
        ]);
        listed.push(ServedModel {
            r#type: Some("image".to_owned()),
            ..served("draw-free")
        });
        let built = setup(Setup {
            exclude: vec!["banned*"],
            probes_per_day: 100.0,
            specs: Vec::new(),
            ..listing(vec![("alpha", listed)])
        });
        built.run_once().await;

        assert_eq!(built.probed(), ["cheap"]);
        let view = built.scheduler.view().unwrap();
        let said: BTreeMap<String, String> = view
            .candidates
            .iter()
            .map(|c| {
                let why = c.reason.as_ref().map(JsString::to_string_lossy);
                (c.model.clone(), why.unwrap_or_else(|| c.state.clone()))
            })
            .collect();
        let expected: BTreeMap<String, String> = [
            ("incumbent", "configured"),
            ("cheap", "passed"),
            ("dear", "price above the ceiling"),
            ("unpriced", "price unknown"),
            ("banned-free", "excluded by MODEL_EXCLUDE"),
            ("tts-1-free", "not a chat model"),
            ("draw-free", "not a chat model"),
        ]
        .into_iter()
        .map(|(m, why)| (m.to_owned(), why.to_owned()))
        .collect();
        assert_eq!(said, expected);
        assert_eq!(view.price_ceiling, 4.0);
        assert_eq!(view.ceiling_from, CeilingFrom::ConfiguredModels);
    });
}

#[test]
fn takes_the_ceiling_from_the_dearest_configured_model_tiers_included_or_from_the_setting() {
    isolated(|| async {
        let lists = || {
            vec![
                ("alpha", models(&["incumbent"])),
                ("beta", models(&["other-incumbent"])),
            ]
        };
        assert_eq!(setup(listing(lists())).scheduler.ceiling().value, 4.0);
        let tiers = setup(Setup {
            specs: vec!["beta:tier-model", "gamma:dear"],
            ..listing(lists())
        });
        assert_eq!(tiers.scheduler.ceiling().value, 20.0);
        let set = setup(Setup {
            ceiling: Some(2.0),
            ..listing(lists())
        });
        let ceiling = set.scheduler.ceiling();
        assert_eq!(
            (ceiling.value, ceiling.from),
            (2.0, CeilingFrom::ModelPriceCeiling)
        );
        assert_eq!(setup(listing(Vec::new())).scheduler.ceiling().value, 0.0);
    });
}

#[test]
fn calls_no_other_model_on_a_pinned_seat() {
    isolated(|| async {
        let built = setup(Setup {
            pins: vec![("alpha", "incumbent")],
            ..listing(vec![
                ("alpha", models(&["cheap", "a-free"])),
                ("beta", models(&["b-free"])),
            ])
        });
        built.run_once().await;
        assert_eq!(built.probed(), ["b-free"]);
    });
}

#[test]
fn probes_never_tried_models_first_free_before_paid_and_newest_first() {
    isolated(|| async {
        let at = |id: &str, created: f64| ServedModel {
            created_at: Some(created),
            ..served(id)
        };
        let built = setup(Setup {
            probes_per_day: 100.0,
            ..listing(vec![(
                "alpha",
                vec![at("older", 1.0), at("newer", 2.0), at("a-free", 0.0)],
            )])
        });
        built.run_once().await;
        assert_eq!(built.probed(), ["a-free", "newer", "older"]);
    });
}

#[test]
fn is_not_held_by_three_free_models_that_always_answer_429() {
    isolated(|| async {
        let built = setup(Setup {
            behaviour: Rc::new(|model| {
                if model.ends_with("-free") {
                    Behaviour::RateLimited
                } else {
                    Behaviour::Passes
                }
            }),
            ..listing(vec![(
                "alpha",
                models(&["one-free", "two-free", "three-free", "paid-new"]),
            )])
        });
        built.run_once().await;
        assert_eq!(built.probed(), ["one-free", "two-free", "three-free"]);

        built.advance(DAY_MS);
        built.run_once().await;
        assert_eq!(built.probed()[3], "paid-new");
        assert_eq!(built.row("alpha", "paid-new").state, "passed");
        assert_eq!(built.probed().len(), 6);
    });
}

#[test]
fn starts_at_most_model_probes_per_day_probes_in_a_day_and_none_when_it_is_0() {
    isolated(|| async {
        let with = |probes_per_day| Setup {
            probes_per_day,
            ..listing(vec![(
                "alpha",
                models(&["one-free", "two-free", "three-free", "four-free"]),
            )])
        };
        let run = setup(with(2.0));
        run.run_once().await;
        run.run_once().await;
        assert_eq!(run.probed().len(), 2);

        let none = setup(with(0.0));
        none.run_once().await;
        assert!(none.probed().is_empty());
        assert_eq!(none.roster.list().len(), 4);
    });
}

// ── results ─────────────────────────────────────────────────────────────────

#[test]
fn rejects_a_model_that_keeps_stopping_at_max_tokens_for_30_days() {
    isolated(|| async {
        let built = setup(Setup {
            behaviour: Rc::new(|_| Behaviour::CutOff),
            ..listing(vec![("alpha", models(&["long-free"]))])
        });
        built.run_once().await;
        let row = built.row("alpha", "long-free");
        assert_eq!(row.state, "rejected");
        assert_eq!(row.failed_check.as_deref(), Some("answers"));

        built.advance(30.0 * DAY_MS - 1.0);
        built.run_once().await;
        assert_eq!(built.probed().len(), 1);
        built.advance(1.0);
        built.run_once().await;
        assert_eq!(built.probed().len(), 2);
    });
}

#[test]
fn writes_a_roster_row_for_a_failed_probe() {
    isolated(|| async {
        let built = setup(Setup {
            behaviour: Rc::new(|_| Behaviour::RateLimited),
            ..listing(vec![("alpha", models(&["one-free"]))])
        });
        built.run_once().await;
        let row = built.row("alpha", "one-free");
        assert_eq!(row.state, "unmeasured");
        assert!(row.reason.unwrap().to_string_lossy().contains("429"));
    });
}

// ── the budget gate ─────────────────────────────────────────────────────────

fn paid_and_free() -> Lists {
    vec![("alpha", models(&["paid-new", "a-free"]))]
}

#[test]
fn starts_no_paid_call_once_the_wall_is_reached_while_free_models_are_still_probed() {
    isolated(|| async {
        let built = setup(Setup {
            budget: Budget::Gate(Rc::new(|_| Ok(false))),
            ..listing(paid_and_free())
        });
        built.run_once().await;
        assert_eq!(built.probed(), ["a-free", "paid-new"]);
        // Refused: not an attempt and no verdict.
        let row = built.row("alpha", "paid-new");
        assert_eq!((row.state.as_str(), row.attempts), ("found", 0.0));
        assert_eq!(built.roster.attempts_since(0.0).unwrap(), 1.0);
    });
}

#[test]
fn probes_no_paid_model_without_a_budget_manager() {
    isolated(|| async {
        let built = setup(Setup {
            budget: Budget::Absent,
            ..listing(paid_and_free())
        });
        built.run_once().await;
        let row = built.row("alpha", "paid-new");
        assert_eq!((row.state.as_str(), row.attempts), ("found", 0.0));
        assert_eq!(built.row("alpha", "a-free").state, "passed");
    });
}

struct Quiet;

impl BudgetEventBus for Quiet {
    fn emit(&self, _: BudgetEvent) -> Result<(), AppError> {
        Ok(())
    }
}

#[test]
fn sends_nothing_for_a_paid_model_once_a_wall_of_the_real_budget_manager_is_reached() {
    isolated(|| async {
        let daily = BudgetConfigUpdate {
            daily_limit_usd: Some(1.0),
            ..BudgetConfigUpdate::default()
        };
        let daemon = BudgetConfigUpdate {
            sub_limits: Some(SubLimitsUpdate {
                daemon_daily_usd: Some(1.0),
                agent_default_usd: Some(0.0),
                verification_pct: Some(0.15),
            }),
            ..BudgetConfigUpdate::default()
        };
        for (wall, limits) in [("daily", daily), ("daemon", daemon)] {
            let dir = TempDir::new().unwrap();
            let storage = Rc::new(daemon_storage::DaemonStorage::open(
                &dir.join(&format!("{wall}.db")),
            ));
            let budget = Rc::new(UnifiedBudgetManager::new(
                storage,
                Rc::new(Quiet),
                Some(Rc::new(|_| None)),
                BudgetProcessOptions::default(),
            ));
            budget.update_config(&limits).unwrap();
            budget
                .record_cost(1.0, BudgetSource::Daemon, &CostMetadata::default())
                .unwrap();
            let asked = Rc::new(Cell::new(0));
            let (gate, count) = (budget.clone(), asked.clone());
            let built = setup(Setup {
                budget: Budget::Gate(Rc::new(move |cost| {
                    count.set(count.get() + 1);
                    gate.can_spend(
                        cost,
                        BudgetSource::Daemon,
                        None,
                        BudgetGateOptions::default(),
                    )
                    .map_err(|e| AppError::new(e.to_string()))
                })),
                ..listing(paid_and_free())
            });
            built.run_once().await;
            // The fake provider answers in order, so a paid probe that called it would have a verdict.
            assert_eq!(built.probed(), ["a-free", "paid-new"], "{wall}");
            assert!(asked.get() > 0, "{wall}");
            assert_eq!(built.row("alpha", "a-free").state, "passed", "{wall}");
            let row = built.row("alpha", "paid-new");
            assert_eq!((row.state.as_str(), row.attempts), ("found", 0.0), "{wall}");
        }
    });
}

#[test]
fn gives_no_verdict_when_the_wall_is_reached_part_way() {
    isolated(|| async {
        let calls = Cell::new(0);
        let built = setup(Setup {
            budget: Budget::Gate(Rc::new(move |_| {
                calls.set(calls.get() + 1);
                Ok(calls.get() <= 2)
            })),
            ..listing(vec![("alpha", models(&["paid-new"]))])
        });
        built.run_once().await;
        let row = built.row("alpha", "paid-new");
        assert_eq!(
            (row.state.as_str(), row.attempts, row.next_attempt_at),
            ("found", 1.0, None)
        );
    });
}

// ── what an operator reads ──────────────────────────────────────────────────

#[test]
fn shows_the_pins_the_owners_model_a_list_does_not_name_and_a_bench() {
    isolated(|| async {
        let built = setup(Setup {
            pins: vec![("alpha", "incumbent")],
            ..listing(vec![("alpha", models(&["cheap"])), ("beta", Vec::new())])
        });
        let ids = |ids: &[&str]| -> Vec<String> { ids.iter().map(|i| (*i).to_owned()).collect() };
        built
            .roster
            .sync("alpha", &ids(&["cheap", "incumbent"]), 1.0)
            .unwrap();
        built.roster.sync("alpha", &ids(&["cheap"]), 2.0).unwrap();
        let until = built
            .roster
            .bench("alpha", "cheap", DAY_MS, "refused", 10.0 * DAY_MS)
            .unwrap();

        let view = built.scheduler.view().unwrap();

        assert_eq!(view.pins, ["alpha:incumbent"]);
        let own = |seat: &str, model: &str, price, reason: &str| RosterCandidate {
            seat: seat.to_owned(),
            model: model.to_owned(),
            state: "configured".to_owned(),
            price: Some(price),
            reason: Some(JsString::from(reason)),
            ..RosterCandidate::default()
        };
        // Offered though unlisted, so it is not also reported as gone.
        let incumbent: Vec<&RosterCandidate> = view
            .candidates
            .iter()
            .filter(|c| c.model == "incumbent")
            .collect();
        assert_eq!(
            incumbent,
            [&own("alpha", "incumbent", 4.0, "not on the seat's list")]
        );
        assert!(view.candidates.contains(&own(
            "beta",
            "other-incumbent",
            1.0,
            "the seat's list was never read"
        )));
        let cheap = view.candidates.iter().find(|c| c.model == "cheap").unwrap();
        assert_eq!(cheap.benched_until, Some(until));
    });
}
