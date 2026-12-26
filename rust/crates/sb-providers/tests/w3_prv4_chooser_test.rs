//! `selection/model-chooser.test.ts`. `ROUTING_PRESETS.balanced` (a later unit) is stood in by
//! its numbers.
#![allow(clippy::unwrap_used, clippy::float_cmp)]

mod common;
#[path = "common/w3_prv4_selection.rs"]
mod selection;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use common::chain::{logged, world};
use sb_config::config::model_selection_settings::{
    ModelPin, ModelSelectionConfig, ModelSelectionMode,
};
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    RoutingDecision, RoutingWeights, TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_contracts::agents::providers::provider_core_interface::ServedModel;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::json::{self, Value};
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::selection::conversation_hold::{
    HOLD_IDLE_MS, SelectionRun, seat_model_key, with_selection_conversation,
};
use sb_providers::agents::providers::selection::model_chooser::*;
use sb_providers::agents::providers::selection::model_roster::{
    ModelRoster as _, ModelRosterStore, ProbeVerdict,
};
use sb_providers::agents::providers::selection::model_selector::*;
use sb_providers::agents::providers::selection::model_shape::ModelShapeFacts;
use sb_providers::agents::providers::selection::model_verdicts::{ModelRecord, record_of};
use sb_providers::agents::providers::selection::owner_limits::{
    OwnerLimits, OwnerLimitsDeps, PriceOf,
};
use sb_rt::learning::run_provenance::{ProvenanceTask, task_provenance, with_run_provenance};
use sb_values::common::cost_model::ModelRates;
use selection::{Seats, roster};

const HOUR: f64 = 60.0 * 60.0 * 1000.0;

fn price_of(model: &str) -> Option<f64> {
    if model.ends_with("-free") {
        return Some(0.0);
    }
    match model {
        "base-1" | "other-1" => Some(4.0),
        "new-cheap" => Some(1.0),
        "new-mid" => Some(2.0),
        "new-dear" => Some(40.0),
        _ => None,
    }
}

/// `wins` successes out of `n`, for one kind and pooled.
fn record_on(seat: &str, model: &str, wins: usize, n: usize, kind: &str) -> ModelRecord {
    let verdicts = record_of((0..n).map(|i| i < wins));
    ModelRecord {
        seat: seat.to_owned(),
        model: model.to_owned(),
        kinds: vec![(kind.to_owned(), verdicts)],
        pooled: verdicts,
    }
}

fn record(seat: &str, model: &str, wins: usize, n: usize) -> ModelRecord {
    record_on(seat, model, wins, n, "implementation")
}

fn proven(model: &str) -> ModelRecord {
    record("alpha", model, 6, 6)
}

type Records = Rc<RefCell<Vec<ModelRecord>>>;

#[derive(Clone, Default)]
struct World {
    pins: Vec<(&'static str, &'static str)>,
    exclude: Vec<&'static str>,
    ceiling: Option<f64>,
    records: Vec<ModelRecord>,
    passed: Vec<(&'static str, &'static str)>,
    unavailable: Vec<&'static str>,
    seats: Option<Vec<(&'static str, &'static str)>>,
    windows: Vec<(&'static str, f64)>,
}

fn passed(passed: &[(&'static str, &'static str)]) -> World {
    World {
        passed: passed.to_vec(),
        ..World::default()
    }
}

/// The roster and the clock of one test.
struct Bench {
    roster: Rc<ModelRosterStore>,
    now: Rc<Cell<f64>>,
}

impl Bench {
    fn new() -> Self {
        Self {
            roster: roster(),
            now: Rc::new(Cell::new(1_000_000_000.0)),
        }
    }

    fn chooser(&self, world: &World) -> Rc<RosterChooser> {
        self.chooser_over(world, Rc::new(RefCell::new(world.records.clone())))
    }

    fn chooser_over(&self, world: &World, records: Records) -> Rc<RosterChooser> {
        let seats = world
            .seats
            .clone()
            .unwrap_or_else(|| vec![("alpha", "base-1"), ("beta", "other-1")]);
        let mut listed: Vec<(String, Vec<String>)> = seats
            .iter()
            .map(|(seat, model)| ((*seat).to_owned(), vec![(*model).to_owned()]))
            .collect();
        let now = self.now.get();
        for (seat, model) in &world.passed {
            let ids = &mut listed.iter_mut().find(|(s, _)| s == seat).unwrap().1;
            ids.push((*model).to_owned());
            self.roster.sync(seat, ids, now).unwrap();
            let verdict = ProbeVerdict::Passed {
                response_format: None,
            };
            self.roster.record(seat, model, &verdict, now).unwrap();
        }
        let price: PriceOf = Rc::new(|_, model| {
            price_of(model).map(|value| ModelRates {
                input: value,
                output: value,
            })
        });
        let seats = Seats::of(&seats);
        let limits = OwnerLimits::new(OwnerLimitsDeps {
            settings: ModelSelectionConfig {
                mode: ModelSelectionMode::Auto,
                pins: world
                    .pins
                    .iter()
                    .map(|(seat, model)| ModelPin {
                        seat: (*seat).to_owned(),
                        model: (*model).to_owned(),
                    })
                    .collect(),
                exclude: world.exclude.iter().map(|e| (*e).to_owned()).collect(),
                price_ceiling: world.ceiling,
                probes_per_day: 3.0,
            },
            seats: seats.clone(),
            configured_specs: Vec::new(),
            price: price.clone(),
        });
        let windows = world.windows.clone();
        let unavailable = world.unavailable.clone();
        let clock = self.now.clone();
        Rc::new(RosterChooser::new(ChooserDeps {
            limits: Rc::new(limits),
            seats,
            served: Box::new(move |seat| {
                listed
                    .iter()
                    .filter(|(s, _)| s == seat)
                    .flat_map(|(_, ids)| ids)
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
            roster: self.roster.clone(),
            records: Box::new(move || Ok(records.borrow().clone())),
            price,
            facts: Box::new(move |_, model| {
                windows
                    .iter()
                    .find(|(m, _)| *m == model)
                    .map(|(_, window)| ModelShapeFacts {
                        context_window: Some(*window),
                        ..ModelShapeFacts::default()
                    })
            }),
            available: Box::new(move |seat| !unavailable.contains(&seat)),
            weights: Box::new(|| RoutingWeights {
                cost_weight: 0.2,
                capability_weight: 0.4,
                speed_weight: 0.1,
                diversity_weight: 0.3,
            }),
            now: Box::new(move || clock.get()),
        }))
    }

    fn picked(&self, world: &World) -> Option<String> {
        self.picked_for(world, ask())
    }

    fn picked_for(&self, world: &World, request: ChoiceRequest) -> Option<String> {
        self.chooser(world)
            .choose(&request)
            .unwrap()
            .map(|pick| format!("{}:{}", pick.seat, pick.model))
    }

    fn tried(&self, world: &World) -> Option<String> {
        self.tried_for(world, ask())
    }

    fn tried_for(&self, world: &World, request: ChoiceRequest) -> Option<String> {
        self.chooser(world)
            .trial(&request)
            .unwrap()
            .map(|pick| format!("{}:{}", pick.seat, pick.model))
    }

    fn selector(&self, chooser: Rc<RosterChooser>) -> ModelSelector {
        self.recording_selector(chooser, Rc::default())
    }

    fn recording_selector(
        &self,
        chooser: Rc<RosterChooser>,
        decisions: Rc<RefCell<Vec<RoutingDecision>>>,
    ) -> ModelSelector {
        let now = self.now.clone();
        ModelSelector::new(
            chooser,
            Box::new(move |d| {
                decisions.borrow_mut().push(d);
                Ok(())
            }),
            Rc::new(move || now.get()),
        )
    }
}

fn model(seat: &str, model: &str) -> SeatModel {
    SeatModel {
        seat: seat.to_owned(),
        model: model.to_owned(),
    }
}

fn ask() -> ChoiceRequest {
    ChoiceRequest {
        kind: WorkloadType::Implementation,
        role: ChoiceRole::Worker,
        baseline: model("alpha", "base-1"),
        failed: None,
        allows: None,
        tier: None,
        vision: None,
    }
}

fn some(text: &str) -> Option<String> {
    Some(text.to_owned())
}

fn failed(seat: &str, model: &str) -> Option<HashSet<String>> {
    Some(HashSet::from([seat_model_key(seat, model)]))
}

// ── what makes a model replace the current one ──────────────────────────────

#[test]
fn price_alone_never_does() {
    world(|| async {
        let bench = Bench::new();
        assert_eq!(bench.picked(&passed(&[("alpha", "new-cheap")])), None);
    });
}

#[test]
fn a_newcomer_good_at_the_kind_of_work_does_and_says_why() {
    world(|| async {
        let bench = Bench::new();
        let world = World {
            records: vec![proven("new-cheap")],
            ..passed(&[("alpha", "new-cheap")])
        };
        let pick = bench.chooser(&world).choose(&ask()).unwrap().unwrap();

        assert_eq!(pick.seat, "alpha");
        assert_eq!(pick.model, "new-cheap");
        assert!(pick.newcomer);
        assert!(pick.account_listed_model);
        assert_eq!(pick.label.as_deref(), Some("strong"));
        assert_eq!(pick.n, Some(6.0));
        assert_eq!(pick.price, Some(1.0));
        assert!(pick.why.contains("implementation"));
    });
}

#[test]
fn not_one_that_scores_under_the_measured_current_model() {
    world(|| async {
        let bench = Bench::new();
        let world = World {
            records: vec![
                record("alpha", "base-1", 20, 20),
                record("alpha", "new-cheap", 5, 7),
            ],
            ..passed(&[("alpha", "new-cheap")])
        };
        assert_eq!(bench.picked(&world), None);
    });
}

#[test]
fn not_one_proven_on_another_kind_of_work() {
    world(|| async {
        let bench = Bench::new();
        let world = World {
            records: vec![record_on("alpha", "new-cheap", 6, 6, "planning")],
            ..passed(&[("alpha", "new-cheap")])
        };
        assert_eq!(bench.picked(&world), None);
    });
}

#[test]
fn another_of_the_owners_own_models_only_when_the_current_one_is_weak() {
    world(|| async {
        let bench = Bench::new();
        let good = record("beta", "other-1", 6, 6);
        let with = |records: Vec<ModelRecord>| World {
            records,
            ..World::default()
        };
        assert_eq!(bench.picked(&with(vec![good.clone()])), None);
        let mixed = record("alpha", "base-1", 4, 6);
        assert_eq!(bench.picked(&with(vec![good.clone(), mixed])), None);
        let weak = record("alpha", "base-1", 1, 8);
        assert_eq!(bench.picked(&with(vec![good, weak])), some("beta:other-1"));
    });
}

#[test]
fn a_reviewers_seat_only_for_a_strong_record_of_ten() {
    world(|| async {
        let bench = Bench::new();
        let with = |n: usize| World {
            records: vec![record("alpha", "new-cheap", n, n)],
            ..passed(&[("alpha", "new-cheap")])
        };
        let review = || ChoiceRequest {
            role: ChoiceRole::Unmeasured,
            kind: WorkloadType::Review,
            ..ask()
        };
        assert_eq!(bench.picked_for(&with(9), review()), None);
        assert_eq!(
            bench.picked_for(&with(10), review()),
            some("alpha:new-cheap")
        );
    });
}

#[test]
fn the_better_worth_of_two_by_the_presets_weights() {
    world(|| async {
        let bench = Bench::new();
        let world = World {
            records: vec![proven("new-mid"), proven("new-cheap")],
            ..passed(&[("alpha", "new-mid"), ("alpha", "new-cheap")])
        };
        assert_eq!(bench.picked(&world), some("alpha:new-cheap"));
    });
}

// ── the owner's limits ──────────────────────────────────────────────────────

fn limited(model: &'static str) -> World {
    World {
        records: vec![proven(model)],
        ..passed(&[("alpha", model)])
    }
}

#[test]
fn never_pick_a_model_over_the_owners_limits() {
    world(|| async {
        for (why, world) in [
            ("an unknown price", limited("new-unpriced")),
            ("a price over the ceiling", limited("new-dear")),
            (
                "MODEL_EXCLUDE",
                World {
                    exclude: vec!["new-*"],
                    ..limited("new-cheap")
                },
            ),
            (
                "a seat pinned to its current model",
                World {
                    pins: vec![("alpha", "base-1")],
                    ..limited("new-cheap")
                },
            ),
            (
                "a smaller context window",
                World {
                    windows: vec![("base-1", 200_000.0), ("new-cheap", 100_000.0)],
                    ..limited("new-cheap")
                },
            ),
        ] {
            let bench = Bench::new();
            assert_eq!(bench.picked(&world), None, "{why}");
        }
    });
}

#[test]
fn an_explicit_ceiling_admits_what_the_derived_one_refuses() {
    world(|| async {
        let bench = Bench::new();
        let world = World {
            ceiling: Some(50.0),
            ..limited("new-dear")
        };
        assert_eq!(bench.picked(&world), some("alpha:new-dear"));
    });
}

#[test]
fn model_pins_moves_the_pinned_seat_to_its_pin_without_any_verdict() {
    world(|| async {
        let bench = Bench::new();
        let world = World {
            pins: vec![("alpha", "new-mid")],
            ..World::default()
        };
        let pick = bench.chooser(&world).choose(&ask()).unwrap().unwrap();
        assert_eq!(pick.seat, "alpha");
        assert_eq!(pick.model, "new-mid");
        assert!(!pick.newcomer);
        let request = ChoiceRequest {
            failed: failed("alpha", "new-mid"),
            ..ask()
        };
        assert_eq!(bench.picked_for(&world, request), None);
    });
}

#[test]
fn reads_an_opencode_id_the_same_with_and_without_the_seats_namespace() {
    world(|| async {
        let bench = Bench::new();
        let world = World {
            seats: Some(vec![("opencode", "opencode/base-1"), ("beta", "other-1")]),
            records: vec![
                record("opencode", "base-1", 1, 8),
                record("beta", "other-1", 6, 6),
            ],
            ..World::default()
        };
        let request = ChoiceRequest {
            baseline: model("opencode", "opencode/base-1"),
            ..ask()
        };
        assert_eq!(bench.picked_for(&world, request), some("beta:other-1"));
    });
}

#[test]
fn never_pick_a_benched_model_one_that_left_its_list_or_one_that_failed_the_conversation() {
    world(|| async {
        let bench = Bench::new();
        let base = limited("new-cheap");
        assert_eq!(bench.picked(&base), some("alpha:new-cheap"));
        let request = ChoiceRequest {
            failed: failed("alpha", "new-cheap"),
            ..ask()
        };
        assert_eq!(bench.picked_for(&base, request), None);
        bench
            .roster
            .bench("alpha", "new-cheap", HOUR, "refused", bench.now.get())
            .unwrap();
        assert_eq!(bench.picked(&base), None);
        bench.now.set(bench.now.get() + 2.0 * HOUR);
        bench
            .roster
            .sync("alpha", &["base-1".to_owned()], bench.now.get())
            .unwrap();
        let unlisted = World {
            records: base.records.clone(),
            ..World::default()
        };
        assert_eq!(bench.chooser(&unlisted).choose(&ask()).unwrap(), None);
    });
}

#[test]
fn a_paid_model_never_takes_over_from_a_free_one_while_a_free_seat_is_live() {
    world(|| async {
        let bench = Bench::new();
        let free = |unavailable: Vec<&'static str>| World {
            seats: Some(vec![("alpha", "base-free"), ("beta", "other-1")]),
            records: vec![record("beta", "new-cheap", 6, 6)],
            ceiling: Some(10.0),
            unavailable,
            ..passed(&[("beta", "new-cheap")])
        };
        let request = || ChoiceRequest {
            baseline: model("alpha", "base-free"),
            ..ask()
        };
        assert_eq!(bench.picked_for(&free(Vec::new()), request()), None);
        assert_eq!(
            bench.picked_for(&free(vec!["alpha"]), request()),
            some("beta:new-cheap")
        );
    });
}

// ── the choice is held for the conversation ─────────────────────────────────

/// `{ buildPickedProvider: () => null }`, with what a test adds to it.
#[derive(Default)]
struct Providers {
    chooses_models: Option<bool>,
    active: RefCell<Option<ActiveInfo>>,
}

impl PickedProviders for Providers {
    fn chooses_models(&self) -> Option<bool> {
        self.chooses_models
    }
    fn get_active_info(&self, _: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(self.active.borrow().clone())
    }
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

fn active(model: &str, mode: &str) -> Option<ActiveInfo> {
    Some(ActiveInfo {
        provider_name: Some("alpha".to_owned()),
        model: Some(model.to_owned()),
        selection_mode: Some(mode.to_owned()),
    })
}

fn request() -> SubstitutionRequest {
    let mut request = SubstitutionRequest::new(WorkloadType::Implementation, "alpha");
    request.model = Some("base-1".to_owned());
    request
}

fn run_of(chat: &str, task: &str) -> SelectionRun {
    SelectionRun {
        chat_id: chat.to_owned(),
        task_run_id: Some(task.to_owned()),
        ..SelectionRun::default()
    }
}

fn chat() -> SelectionRun {
    run_of("owner", "run-1")
}

struct Held {
    bench: Bench,
    records: Records,
    selector: ModelSelector,
}

impl Held {
    fn new() -> Self {
        let bench = Bench::new();
        let records: Records = Rc::new(RefCell::new(vec![proven("new-cheap")]));
        let chooser = bench.chooser_over(&passed(&[("alpha", "new-cheap")]), records.clone());
        let selector = bench.selector(chooser);
        Self {
            bench,
            records,
            selector,
        }
    }

    fn records(&self, records: Vec<ModelRecord>) {
        *self.records.borrow_mut() = records;
    }

    fn choose_as(&self, run: SelectionRun, task: Option<ProvenanceTask<'_>>) -> Option<String> {
        with_run_provenance(task.map(task_provenance), || {
            with_selection_conversation(run, || {
                self.selector
                    .substitute(&Providers::default(), &request())
                    .unwrap()
                    .map(|s| s.pick.model)
            })
        })
    }

    fn choose(&self) -> Option<String> {
        self.choose_as(chat(), None)
    }

    fn member_failed(&self, seat: &str, model: &str) {
        with_selection_conversation(chat(), || self.selector.member_failed(seat, model));
    }
}

#[test]
fn the_next_message_of_the_chat_keeps_the_model_and_a_new_chat_decides_again() {
    world(|| async {
        let held = Held::new();
        assert_eq!(held.choose(), some("new-cheap"));
        held.records(Vec::new());
        let task = ProvenanceTask {
            id: "run-2",
            origin: Some("user"),
            ..ProvenanceTask::default()
        };
        assert_eq!(
            held.choose_as(run_of("owner", "run-2"), Some(task)),
            some("new-cheap")
        );
        assert_eq!(held.choose_as(run_of("guest", "run-3"), None), None);
    });
}

#[test]
fn a_kept_no_change_stays_too() {
    world(|| async {
        let held = Held::new();
        held.records(Vec::new());
        assert_eq!(held.choose(), None);
        held.records(vec![proven("new-cheap")]);
        assert_eq!(held.choose(), None);
        held.bench
            .now
            .set(held.bench.now.get() + HOLD_IDLE_MS + 1.0);
        assert_eq!(held.choose(), some("new-cheap"));
    });
}

#[test]
fn a_campaign_daemon_or_agent_task_run_decides_for_itself() {
    world(|| async {
        let id = ProvenanceTask {
            id: "run-2",
            ..ProvenanceTask::default()
        };
        for task in [
            ProvenanceTask {
                campaign_id: Some("c1"),
                ..id
            },
            ProvenanceTask {
                origin: Some("daemon"),
                ..id
            },
            ProvenanceTask {
                agent_id: Some("a1"),
                ..id
            },
        ] {
            let held = Held::new();
            assert_eq!(held.choose(), some("new-cheap"));
            held.records(Vec::new());
            assert_eq!(held.choose_as(run_of("owner", "run-2"), Some(task)), None);
        }
    });
}

#[test]
fn a_model_that_failed_a_conversation_is_not_picked_for_it_again() {
    world(|| async {
        let held = Held::new();
        assert_eq!(held.choose(), some("new-cheap"));
        held.member_failed("alpha", "new-cheap");
        assert_eq!(held.choose(), None);
        held.bench.now.set(held.bench.now.get() + HOUR);
        assert_eq!(held.choose(), None);
        let guest = SelectionRun {
            chat_id: "guest".to_owned(),
            ..SelectionRun::default()
        };
        assert_eq!(held.choose_as(guest, None), some("new-cheap"));
    });
}

#[test]
fn only_the_current_model_failing_opens_a_kept_no_change_again() {
    world(|| async {
        let held = Held::new();
        held.records(Vec::new());
        assert_eq!(held.choose(), None);
        held.records(vec![proven("new-cheap")]);
        held.member_failed("beta", "other-1");
        assert_eq!(held.choose(), None);
        held.member_failed("alpha", "base-1");
        assert_eq!(held.choose(), some("new-cheap"));
    });
}

#[test]
fn an_owners_change_of_the_chats_model_opens_the_choice_again() {
    world(|| async {
        let held = Held::new();
        let live = Providers::default();
        *live.active.borrow_mut() = active("base-1", "strada-preference-bias");
        let pick = || {
            with_selection_conversation(chat(), || {
                let mut request = request();
                request.identity_key = Some("owner".to_owned());
                held.selector
                    .substitute(&live, &request)
                    .unwrap()
                    .map(|s| s.pick.model)
            })
        };
        held.records(Vec::new());
        assert_eq!(pick(), None);
        held.records(vec![proven("new-cheap")]);
        *live.active.borrow_mut() = active("base-2", "strada-preference-bias");
        // An unpinned /model choice is what the pick is measured against, not a pin.
        assert_eq!(pick(), some("new-cheap"));
    });
}

#[test]
fn leaves_a_hard_pin_a_delegated_node_and_a_sub_agents_own_tier_alone() {
    world(|| async {
        let held = Held::new();
        let pinned = Providers::default();
        *pinned.active.borrow_mut() = active("base-1", "strada-hard-pin");
        let mut owned = request();
        owned.identity_key = Some("owner".to_owned());
        let answer =
            with_selection_conversation(chat(), || held.selector.substitute(&pinned, &owned));
        assert_eq!(answer.unwrap(), None);
        let delegated = SelectionRun {
            delegated: Some(true),
            ..chat()
        };
        let answer = with_selection_conversation(delegated, || {
            held.selector.substitute(&Providers::default(), &request())
        });
        assert_eq!(answer.unwrap(), None);
        let chooses_none = Providers {
            chooses_models: Some(false),
            ..Providers::default()
        };
        let answer = with_selection_conversation(chat(), || {
            held.selector.substitute(&chooses_none, &request())
        });
        assert_eq!(answer.unwrap(), None);
        assert!(logged("info", "Model pick").is_empty());
    });
}

#[test]
fn shows_a_substitution_in_the_routing_view_naming_both_models() {
    world(|| async {
        let bench = Bench::new();
        let decisions: Rc<RefCell<Vec<RoutingDecision>>> = Rc::default();
        let shown =
            bench.recording_selector(bench.chooser(&limited("new-cheap")), decisions.clone());

        let mut asked = request();
        asked.identity_key = Some("owner".to_owned());
        asked.task = Some(TaskClassification {
            r#type: TaskType::Debugging,
            complexity: TaskComplexity::Moderate,
            criticality: TaskCriticality::Medium,
        });
        shown.substitute(&Providers::default(), &asked).unwrap();

        let decisions = decisions.borrow();
        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0].provider, "alpha");
        assert_eq!(decisions[0].model.as_deref(), Some("new-cheap"));
        assert_eq!(decisions[0].identity_key.as_deref(), Some("owner"));
        assert!(
            decisions[0]
                .reason
                .contains("alpha:new-cheap instead of alpha:base-1")
        );
    });
}

/// The meta of every "Model pick" line.
fn pick_lines() -> Vec<Value> {
    logged("info", "Model pick")
        .into_iter()
        .filter(|line| line.message == "Model pick")
        .map(|line| json::parse(&line.meta).unwrap())
        .collect()
}

#[test]
fn explains_a_choice_in_one_line_once_per_conversation() {
    world(|| async {
        let held = Held::new();
        held.choose();
        held.choose();
        let lines = pick_lines();
        assert_eq!(lines.len(), 1);
        let line = &lines[0];
        for (key, value) in [
            ("seat", Value::from("alpha")),
            ("model", Value::from("new-cheap")),
            ("baseline", Value::from("alpha:base-1")),
            ("substituted", Value::Bool(true)),
            ("label", Value::from("strong")),
            ("n", Value::Number(6.0)),
            ("held", Value::Bool(true)),
        ] {
            assert_eq!(line.get(key), Some(&value), "{key}");
        }
    });
}

// ── the line of a choice that changes nothing ───────────────────────────────

#[test]
fn carries_the_current_models_own_record_and_price_and_is_written_though_nothing_holds_it() {
    world(|| async {
        let bench = Bench::new();
        let measured = World {
            records: vec![record("alpha", "base-1", 3, 6)],
            ..World::default()
        };
        let mut asked = request();
        asked.held = Some(false);
        bench
            .selector(bench.chooser(&measured))
            .substitute(&Providers::default(), &asked)
            .unwrap();

        let price = bench
            .chooser(&measured)
            .standing(
                WorkloadType::Implementation,
                ChoiceRole::Worker,
                &model("alpha", "base-1"),
            )
            .unwrap()
            .price
            .unwrap();
        assert_eq!(logged("info", "").len(), 1);
        let lines = pick_lines();
        assert_eq!(lines.len(), 1);
        let Value::Object(line) = &lines[0] else {
            panic!("no meta")
        };
        let expected = [
            ("kind", Value::from("implementation")),
            ("seat", Value::from("alpha")),
            ("model", Value::from("base-1")),
            ("baseline", Value::from("alpha:base-1")),
            ("substituted", Value::Bool(false)),
            ("label", Value::from("mixed")),
            ("n", Value::Number(6.0)),
            ("price", Value::Number(price)),
            ("held", Value::Bool(false)),
            (
                "why",
                Value::from("nothing is measured better, so today's choice stands"),
            ),
        ];
        assert_eq!(line.iter().count(), expected.len(), "{line:?}");
        for (key, value) in expected {
            assert_eq!(line.get(key), Some(&value), "{key}");
        }
    });
}

#[test]
fn says_unproven_no_verdict_and_an_unknown_price_of_a_model_nothing_is_known_about() {
    world(|| async {
        let bench = Bench::new();
        let standing = bench
            .chooser(&World::default())
            .standing(
                WorkloadType::Review,
                ChoiceRole::Unmeasured,
                &model("alpha", "nobody-priced"),
            )
            .unwrap();

        assert_eq!(
            standing,
            Standing {
                label: "unproven".to_owned(),
                n: 0.0,
                price: None,
            }
        );
    });
}

// ── what the asking place may take ──────────────────────────────────────────

fn both() -> World {
    World {
        records: vec![proven("new-cheap"), proven("new-mid")],
        ..passed(&[("alpha", "new-cheap"), ("alpha", "new-mid")])
    }
}

fn not_cheap() -> ChoiceRequest {
    ChoiceRequest {
        allows: Some(Rc::new(|candidate: &SeatModel| {
            candidate.model != "new-cheap"
        })),
        ..ask()
    }
}

fn tier(tier: Tier) -> ChoiceRequest {
    ChoiceRequest {
        tier: Some(tier),
        ..ask()
    }
}

#[test]
fn leaves_out_what_it_does_not_allow_a_pinned_model_included() {
    world(|| async {
        let bench = Bench::new();
        assert_eq!(
            bench.picked_for(&both(), not_cheap()),
            some("alpha:new-mid")
        );
        let pinned = World {
            pins: vec![("alpha", "new-cheap")],
            ..both()
        };
        assert_eq!(bench.picked_for(&pinned, not_cheap()), None);
    });
}

#[test]
fn never_costs_more_than_the_current_model_for_a_cheap_tier_and_takes_the_best_for_a_premium_one() {
    world(|| async {
        let bench = Bench::new();
        let dear = World {
            ceiling: Some(100.0),
            ..limited("new-dear")
        };
        assert_eq!(bench.picked(&dear), some("alpha:new-dear"));
        assert_eq!(bench.picked_for(&dear, tier(Tier::Cheap)), None);
        let ranked = World {
            records: vec![record("alpha", "new-cheap", 7, 9), proven("new-mid")],
            ..passed(&[("alpha", "new-cheap"), ("alpha", "new-mid")])
        };
        assert_eq!(
            bench.picked_for(&ranked, tier(Tier::Premium)),
            some("alpha:new-mid")
        );
    });
}

#[test]
fn keeps_a_local_tier_on_local_seats() {
    world(|| async {
        let bench = Bench::new();
        assert_eq!(bench.picked_for(&both(), tier(Tier::Local)), None);
    });
}

#[test]
fn takes_only_a_model_known_to_see_images_when_the_work_needs_it() {
    world(|| async {
        let bench = Bench::new();
        let request = ChoiceRequest {
            vision: Some(true),
            ..ask()
        };
        assert_eq!(bench.picked_for(&both(), request), None);
    });
}

// ── the trial ───────────────────────────────────────────────────────────────

const PASSED: [(&str, &str); 2] = [("alpha", "new-cheap"), ("alpha", "new-mid")];

fn with_records(records: Vec<ModelRecord>, newcomers: &[(&'static str, &'static str)]) -> World {
    World {
        records,
        ..passed(newcomers)
    }
}

#[test]
fn finishes_the_newcomer_with_the_most_verdicts_before_starting_another() {
    world(|| async {
        let bench = Bench::new();
        let world = with_records(vec![record("alpha", "new-mid", 2, 3)], &PASSED);
        assert_eq!(bench.tried(&world), some("alpha:new-mid"));
    });
}

#[test]
fn stops_at_weak_and_at_ten_verdicts_without_good() {
    world(|| async {
        let bench = Bench::new();
        let only =
            |wins, n| with_records(vec![record("alpha", "new-cheap", wins, n)], &PASSED[..1]);
        assert_eq!(bench.tried(&only(0, 4)), some("alpha:new-cheap"));
        assert_eq!(bench.tried(&only(0, 5)), None);
        assert_eq!(bench.tried(&only(5, 9)), some("alpha:new-cheap"));
        assert_eq!(bench.tried(&only(5, 10)), None);
    });
}

#[test]
fn keeps_trying_a_good_newcomer_until_it_can_replace_the_current_model_and_then_it_does() {
    world(|| async {
        for (successes, n) in [(30, 30), (28, 30), (27, 30), (25, 25)] {
            let bench = Bench::new();
            let current = record("alpha", "base-1", successes, n);
            let with = |flawless| {
                with_records(
                    vec![
                        current.clone(),
                        record("alpha", "new-cheap", flawless, flawless),
                    ],
                    &PASSED[..1],
                )
            };
            // A flawless newcomer: tried until it qualifies, chosen from then on.
            let mut flawless = 5;
            while flawless < 30 {
                if bench.picked(&with(flawless)).is_some() {
                    break;
                }
                assert_eq!(
                    bench.tried(&with(flawless)),
                    some("alpha:new-cheap"),
                    "after {flawless} of {flawless}"
                );
                flawless += 1;
            }
            assert!(flawless < 30);
            assert_eq!(bench.tried(&with(flawless)), None);
        }
    });
}

#[test]
fn ends_a_good_newcomers_trial_at_thirty_verdicts_when_more_cannot_change_its_record() {
    world(|| async {
        let bench = Bench::new();
        let current = record("alpha", "base-1", 30, 30);
        let with = |n| {
            with_records(
                vec![current.clone(), record("alpha", "new-cheap", 24, n)],
                &PASSED[..1],
            )
        };
        assert_eq!(bench.tried(&with(29)), some("alpha:new-cheap"));
        assert_eq!(bench.tried(&with(30)), None);
    });
}

#[test]
fn gives_a_model_that_files_no_verdict_thirty_turns_on_a_kind_then_the_next_one_its_turn() {
    world(|| async {
        let bench = Bench::new();
        let same = bench.chooser(&passed(&PASSED));
        let turns: Vec<Option<String>> = (0..62)
            .map(|_| same.trial(&ask()).unwrap().map(|p| p.model))
            .collect();
        let kinds = |part: &[Option<String>]| part.iter().collect::<HashSet<_>>().len();
        assert_eq!(kinds(&turns[..30]), 1);
        assert_eq!(kinds(&turns[30..60]), 1);
        assert_ne!(turns[30], turns[0]);
        assert_eq!(turns[60..], [None, None]);
        let analysis = ChoiceRequest {
            kind: WorkloadType::Analysis,
            ..ask()
        };
        assert!(same.trial(&analysis).unwrap().is_some());
    });
}

#[test]
fn never_takes_the_owners_own_models_a_model_over_the_limits_or_a_paid_one_while_free_is_live() {
    world(|| async {
        let bench = Bench::new();
        assert_eq!(bench.tried(&World::default()), None);
        let excluded = World {
            exclude: vec!["new-*"],
            ..passed(&PASSED)
        };
        assert_eq!(bench.tried(&excluded), None);
        let pinned = World {
            pins: vec![("alpha", "base-1")],
            ..passed(&PASSED)
        };
        assert_eq!(bench.tried(&pinned), None);
        let free = World {
            seats: Some(vec![("alpha", "own-free")]),
            ..passed(&PASSED[..1])
        };
        let request = ChoiceRequest {
            baseline: model("alpha", "own-free"),
            ..ask()
        };
        assert_eq!(bench.tried_for(&free, request), None);
    });
}

#[test]
fn takes_every_fifth_low_risk_pick_of_a_kind_and_no_other_pick() {
    world(|| async {
        let bench = Bench::new();
        let selector = bench.selector(bench.chooser(&passed(&PASSED[..1])));
        let turn = |trial: bool, kind: WorkloadType, role: ChoiceRole| {
            let mut asked = request();
            asked.kind = kind;
            asked.role = Some(role);
            asked.held = Some(false);
            asked.trial = Some(trial);
            selector
                .substitute(&Providers::default(), &asked)
                .unwrap()
                .map(|s| s.pick.model)
        };
        let worker = |trial, kind| turn(trial, kind, ChoiceRole::Worker);

        let untried: Vec<String> = (0..20)
            .filter_map(|_| worker(false, WorkloadType::Implementation))
            .collect();
        assert!(untried.is_empty());
        let low: Vec<(Option<String>, Option<String>)> = (0..10)
            .map(|_| {
                (
                    worker(true, WorkloadType::Implementation),
                    worker(true, WorkloadType::Analysis),
                )
            })
            .collect();
        let firsts: Vec<Option<&str>> = low.iter().map(|(first, _)| first.as_deref()).collect();
        let tried = Some("new-cheap");
        assert_eq!(
            firsts,
            [None, None, None, None, tried, None, None, None, None, tried]
        );
        let seconds = low.iter().filter(|(_, s)| s.as_deref() == tried).count();
        assert_eq!(seconds, 2);
        let reviews: Vec<String> = (0..10)
            .filter_map(|_| turn(true, WorkloadType::Review, ChoiceRole::Unmeasured))
            .collect();
        assert!(reviews.is_empty());
    });
}
