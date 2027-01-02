//! Recorded over drawn inputs from the original (`W12-ENG1/record-supervisor-picks.ts`):
//! `assignNodes` with the real selector, chooser and roster making the picks, the slices a run's
//! budget hands its nodes, and the deadline helpers.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use sb_config::config::model_selection_settings::{
    ModelPin, ModelSelectionConfig, ModelSelectionMode,
};
use sb_contracts::AppError;
use sb_contracts::agent_core::control::budget::TokenUsage;
use sb_contracts::agent_core::routing::routing_types::RoutingPreset;
use sb_contracts::agents::providers::provider_core_interface::ServedModel;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::goals::types::{GoalNode, GoalStatus};
use sb_goals::supervisor::supervisor_types::{
    CapabilityProfile, CapabilitySource, CapabilityTag, Preference, TaggedGoalNode,
};
use sb_js::json::{Object, Value};
use sb_kernel::agent_core::control::budget::{create_budget, create_child_budget_pool};
use sb_kernel::agent_core::routing::routing_presets::routing_preset;
use sb_orchestrate::supervisor::node_model_choice::{NodeRun, supervisor_node_choice};
use sb_orchestrate::supervisor::provider_assigner::{ProviderAssigner, ProviderDescriptor};
use sb_orchestrate::supervisor::supervisor_brain::stop_after_deadline;
use sb_providers::agents::providers::provider_registry::ProbeProvider;
use sb_providers::agents::providers::selection::model_chooser::{
    ChooserDeps, ModelPick, RosterChooser, SeatModel,
};
use sb_providers::agents::providers::selection::model_roster::{
    ModelRosterStore, ProbeCheck, ProbeVerdict,
};
use sb_providers::agents::providers::selection::model_selector::{
    ModelSelector, PickedProviders, install_model_selector,
};
use sb_providers::agents::providers::selection::owner_limits::{
    OwnerLimits, OwnerLimitsDeps, PriceOf,
};
use sb_providers::agents::providers::selection::probe_seats::{ConfiguredSeat, ProbeSeats};
use sb_replay::{Outcome, assert_replay};
use sb_rt::common::asking_a_person::{Deadline, start_deadline, while_asking_a_person};
use sb_rt::{date_now, set_timeout, sleep, start};
use sb_testkit::tests::helpers::usage_ledger_harness::scripted_provider;
use sb_values::common::cost_model::ModelRates;

const SEATS: [&str; 5] = ["opencode", "deepseek", "kimi", "groq", "claude"];

fn list(value: &Value) -> &[Value] {
    match value {
        Value::Array(items) => items,
        other => panic!("not a list: {other:?}"),
    }
}
const NULL: &Value = &Value::Null;
fn at<'a>(value: &'a Value, key: &str) -> &'a Value {
    match value {
        Value::Object(o) => o.get(key).unwrap_or(NULL),
        _ => NULL,
    }
}
fn text(value: &Value) -> String {
    value.as_str().unwrap().to_string_lossy()
}
fn number(value: &Value) -> f64 {
    match value {
        Value::Number(n) => *n,
        other => panic!("not a number: {other:?}"),
    }
}
fn texts(value: &Value) -> Vec<String> {
    list(value).iter().map(text).collect()
}
fn string(s: &str) -> Value {
    Value::String(s.into())
}
fn array(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

fn tag(name: &Value) -> CapabilityTag {
    let name = text(name);
    [
        CapabilityTag::Reasoning,
        CapabilityTag::Vision,
        CapabilityTag::CodeGen,
        CapabilityTag::ToolUse,
        CapabilityTag::LongContext,
        CapabilityTag::Speed,
        CapabilityTag::Cost,
        CapabilityTag::Quality,
        CapabilityTag::Creative,
    ]
    .into_iter()
    .find(|t| t.as_str() == name)
    .unwrap()
}

// ─── assignNodes ──────────────────────────────────────────────────────────────

struct Seats(Vec<String>);

impl ProbeSeats for Seats {
    fn list(&self) -> Vec<ConfiguredSeat> {
        self.0
            .iter()
            .map(|seat| ConfiguredSeat {
                seat: seat.clone(),
                configured_model: "own-model".to_owned(),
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

/// `{ buildPickedProvider: () => ({}) }`.
struct Picked;

impl PickedProviders for Picked {
    fn can_build_picked(&self) -> bool {
        true
    }
    fn build_picked_provider(
        &self,
        _: &ModelPick,
        _: &SeatModel,
        _: Option<&[String]>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(Some(Rc::new(scripted_provider(
            "picked",
            Vec::new(),
            false,
        ))))
    }
}

fn node(input: &Value) -> TaggedGoalNode {
    let profile = at(input, "capabilityProfile");
    let preference = text(at(profile, "preference"));
    TaggedGoalNode {
        node: GoalNode {
            id: text(at(input, "id")),
            parent_id: None,
            task: text(at(input, "task")).as_str().into(),
            depends_on: texts(at(input, "dependsOn")),
            depth: 0.0,
            status: GoalStatus::Pending,
            result: None,
            error: None,
            created_at: 0.0,
            updated_at: 0.0,
            started_at: None,
            completed_at: None,
            retry_count: None,
            redecomposition_count: None,
            review_status: None,
            review_iterations: None,
        },
        capability_profile: CapabilityProfile {
            primary: list(at(profile, "primary")).iter().map(tag).collect(),
            preference: [Preference::Speed, Preference::Cost, Preference::Quality]
                .into_iter()
                .find(|p| p.as_str() == preference)
                .unwrap(),
            confidence: number(at(profile, "confidence")),
            source: CapabilitySource::Heuristic,
        },
        time_budget_notice: None,
        assigned_provider: None,
        assigned_model: None,
    }
}

fn assign(input: Value) -> Value {
    let out: Rc<RefCell<Value>> = Rc::new(RefCell::new(Value::Null));
    let kept = out.clone();
    sb_rt::run(async move {
        let seats = Rc::new(Seats(texts(at(&input, "seats"))));
        let roster =
            Rc::new(ModelRosterStore::new(sb_sqlite::Db::spawn().unwrap(), ":memory:").unwrap());
        for seat in SEATS {
            let listed = texts(at(at(&input, "listed"), seat));
            roster.sync(seat, &listed, 1.0).unwrap();
            for probed in list(at(at(&input, "probed"), seat)) {
                let verdict = if list(probed)[1] == Value::Bool(true) {
                    ProbeVerdict::Passed {
                        response_format: None,
                    }
                } else {
                    ProbeVerdict::Rejected {
                        failed_check: ProbeCheck::Tool,
                        reason: "refused".into(),
                        response_format: None,
                    }
                };
                roster
                    .record(seat, &text(&list(probed)[0]), &verdict, 1.0)
                    .unwrap();
            }
        }
        let prices = at(&input, "prices").clone();
        let price: PriceOf = Rc::new(move |_, model| match at(&prices, model) {
            Value::Number(p) => Some(ModelRates {
                input: *p,
                output: *p,
            }),
            _ => None,
        });
        let limits = OwnerLimits::new(OwnerLimitsDeps {
            settings: ModelSelectionConfig {
                mode: if text(at(&input, "mode")) == "auto" {
                    ModelSelectionMode::Auto
                } else {
                    ModelSelectionMode::Off
                },
                pins: list(at(&input, "pins"))
                    .iter()
                    .map(|p| ModelPin {
                        seat: text(at(p, "seat")),
                        model: text(at(p, "model")),
                    })
                    .collect(),
                exclude: texts(at(&input, "exclude")),
                price_ceiling: None,
                probes_per_day: 3.0,
            },
            seats: seats.clone(),
            configured_specs: Vec::new(),
            price: price.clone(),
        });
        let listed = at(&input, "listed").clone();
        let weights = match text(at(&input, "weights")).as_str() {
            "budget" => RoutingPreset::Budget,
            "balanced" => RoutingPreset::Balanced,
            "performance" => RoutingPreset::Performance,
            other => panic!("preset {other}"),
        };
        let chooser = RosterChooser::new(ChooserDeps {
            limits: Rc::new(limits),
            seats,
            served: Box::new(move |seat| {
                list(at(&listed, seat))
                    .iter()
                    .map(|id| ServedModel {
                        id: text(id),
                        r#type: None,
                        created_at: None,
                        context_window: None,
                        max_output: None,
                        status: None,
                    })
                    .collect()
            }),
            roster: roster.clone(),
            records: Box::new(|| Ok(Vec::new())),
            price,
            facts: Box::new(|_, _| None),
            available: Box::new(|_| true),
            weights: Box::new(move || routing_preset(weights)),
            now: Box::new(|| 2.0),
        });
        let uninstall = install_model_selector(Rc::new(ModelSelector::new(
            Rc::new(chooser),
            Box::new(|_| Ok(())),
            Rc::new(|| 2.0),
        )));

        let providers = list(at(&input, "providers"))
            .iter()
            .map(|p| ProviderDescriptor {
                name: text(at(p, "name")),
                model: text(at(p, "model")),
                scores: at(p, "scores")
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(t, score)| (tag(&string(&t.to_string_lossy())), number(score)))
                    .collect(),
            })
            .collect();
        let dead = texts(at(&input, "dead"));
        let assigner = ProviderAssigner::new(
            providers,
            Rc::new(move |name: &str| !dead.iter().any(|d| d == name)),
            Some(supervisor_node_choice(Rc::new(Picked))),
        );
        for outcome in list(at(&input, "history")) {
            let o = list(outcome);
            let tags: Vec<CapabilityTag> = list(&o[1]).iter().map(tag).collect();
            assigner.record_outcome(&text(&o[0]), &tags, o[2] == Value::Bool(true));
        }
        let nodes: Vec<TaggedGoalNode> = list(at(&input, "nodes")).iter().map(node).collect();
        let run = match at(&input, "run") {
            // An undefined `run` is recorded as a marker object.
            Value::Object(run) if run.get("chatId").is_some() => Some(run),
            _ => None,
        };
        let run = run.map(|run| NodeRun {
            chat_id: text(run.get("chatId").unwrap()),
            task_run_id: run
                .get("taskRunId")
                .filter(|id| id.as_str().is_some())
                .map(text),
        });
        let cap = match at(&input, "cap") {
            Value::Number(cap) => *cap,
            // The original's default.
            _ => 0.6,
        };
        let assigned = assigner.assign_nodes(&nodes, cap, run.as_ref()).unwrap();
        let shown = |v: &Option<String>| v.as_deref().map_or(Value::Null, string);
        *kept.borrow_mut() = array(assigned.iter().map(|n| {
            array([
                string(&n.node.id),
                shown(&n.assigned_provider),
                shown(&n.assigned_model),
            ])
        }));
        uninstall();
        roster.close();
    })
    .unwrap();
    out.borrow().clone()
}

// ─── the slices of a run's budget ────────────────────────────────────────────

fn money(n: f64) -> Value {
    if n.is_finite() {
        Value::Number(n)
    } else {
        Value::Null
    }
}

fn slices(input: &Value) -> Value {
    let cost = match at(input, "costUsd") {
        Value::Number(n) => *n,
        _ => f64::INFINITY,
    };
    let parent = create_budget(number(at(input, "outputTokens")), cost, None);
    let pool = create_child_budget_pool(parent.clone(), number(at(input, "slots")));
    let mut open = Vec::new();
    array(list(at(input, "ops")).iter().map(|op| {
        let op = list(op);
        let kind = text(&op[0]);
        if kind == "open" {
            let child = pool.open();
            let slice = child.child_budget.slice;
            open.push(child);
            return array([Value::Number(slice.output_tokens), money(slice.cost_usd)]);
        }
        let child = &open[number(&op[1]) as usize];
        if kind == "close" {
            child.close();
        } else {
            child.child_budget.parent.debit(TokenUsage {
                input_tokens: 0.0,
                output_tokens: number(&op[2]),
                cost_usd: Some(number(&op[3])),
            });
        }
        let holder = &child.child_budget.parent;
        array([
            Value::Number(parent.remaining_output_tokens()),
            money(parent.remaining_cost_usd()),
            Value::Number(holder.remaining_output_tokens()),
            money(holder.remaining_cost_usd()),
        ])
    }))
}

// ─── the deadline helpers ────────────────────────────────────────────────────

struct Script {
    asks: Vec<(f64, f64, usize)>,
    deadlines: Vec<f64>,
    trace: RefCell<Vec<Value>>,
    held: RefCell<Vec<Deadline>>,
    started: Cell<f64>,
}

impl Script {
    fn note(&self, what: &str, depth: usize) {
        self.trace.borrow_mut().push(array([
            string(what),
            Value::Number(date_now() - self.started.get()),
            Value::Number(depth as f64),
        ]));
    }
}

/// Deadlines nested one in the next, each level's questions asked inside it.
fn enter(script: &Rc<Script>, depth: usize) {
    if depth == script.deadlines.len() {
        return;
    }
    let expired = script.clone();
    let deadline = start_deadline(script.deadlines[depth], move || {
        expired.note("expired", depth);
    });
    let inner = script.clone();
    deadline.run(move || {
        for &(after, ms, under) in &inner.asks {
            if under != depth {
                continue;
            }
            let script = inner.clone();
            set_timeout(after, move || {
                drop(start(while_asking_a_person(move || async move {
                    script.note("asked", depth);
                    sleep(ms).await;
                    script.note("answered", depth);
                })));
            });
        }
        enter(&inner, depth + 1);
    });
    // Held from the outermost in.
    script.held.borrow_mut().insert(0, deadline);
}

fn deadline(input: &Value) -> Value {
    let script = Rc::new(Script {
        asks: list(at(input, "asks"))
            .iter()
            .map(|a| {
                let a = list(a);
                (number(&a[0]), number(&a[1]), number(&a[2]) as usize)
            })
            .collect(),
        deadlines: list(at(input, "deadlines")).iter().map(number).collect(),
        trace: RefCell::default(),
        held: RefCell::default(),
        started: Cell::new(0.0),
    });
    let clears: Vec<(f64, usize)> = list(at(input, "clears"))
        .iter()
        .map(|c| (number(&list(c)[0]), number(&list(c)[1]) as usize))
        .collect();
    let running = script.clone();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        running.started.set(date_now());
        enter(&running, 0);
        for (after, which) in clears {
            let script = running.clone();
            set_timeout(after, move || script.held.borrow()[which].clear());
        }
        // Past every drawn time.
        sleep(100_000.0).await;
    })
    .unwrap();
    let trace = script.trace.borrow().clone();
    Value::Array(trace)
}

fn stop(input: &Value) -> Value {
    let passes: Vec<bool> = list(input)
        .iter()
        .map(|v| *v == Value::Bool(true))
        .collect();
    let out: Rc<RefCell<Value>> = Rc::new(RefCell::new(Value::Null));
    let kept = out.clone();
    sb_rt::run(async move {
        let passed = Rc::new(Cell::new(false));
        let started: Rc<RefCell<Vec<Value>>> = Rc::default();
        let (log, flag) = (started.clone(), passed.clone());
        let guarded = stop_after_deadline(
            Rc::new(move |n: f64| {
                log.borrow_mut().push(Value::Number(n));
                start(async move { Ok::<_, AppError>(n * 2.0) })
            }),
            Rc::new(move || flag.get()),
        );
        let mut answers = Vec::new();
        for (i, value) in passes.into_iter().enumerate() {
            passed.set(value);
            let (key, answer) = match guarded(i as f64).await {
                Ok(n) => ("ok", Value::Number(n)),
                Err(e) => ("err", string(&e.message)),
            };
            let mut one = Object::default();
            one.insert(key, answer);
            answers.push(Value::Object(one));
        }
        let mut all = Object::default();
        all.insert("out", Value::Array(answers));
        all.insert("started", Value::Array(started.borrow().clone()));
        *kept.borrow_mut() = Value::Object(all);
    })
    .unwrap();
    out.borrow().clone()
}

#[test]
fn picks_slices_and_deadlines_over_drawn_inputs_are_the_original_s() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-orchestrate/W12-ENG1/supervisor-picks.json");
    let logs = tempfile::TempDir::new().unwrap();
    sb_log::logger::create_logger("error", &logs.path().join("picks.log").to_string_lossy())
        .unwrap();
    assert_replay(&fixture, |case| {
        Outcome::Ok(match case.op.as_str() {
            "assign" => assign(case.input.clone()),
            "slices" => slices(&case.input),
            "deadline" => deadline(&case.input),
            "stop" => stop(&case.input),
            other => panic!("op {other}"),
        })
    });
}
