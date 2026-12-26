//! Replays `W7-ENG1/surfaces.ts`: the budget and limit functions with what they asked of the
//! budget manager and logged, the supervisor run budget, the flag ids and the factory's
//! refusal. `SB_HELD_OUT_ENG1` names a folder with further recordings.
#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use sb_config::config::config_types::types::tasks::TaskConfig;
use sb_contracts::AppError;
use sb_contracts::agent_core::control::budget::TokenUsage;
use sb_engine::agent_core::engine::budget::*;
use sb_engine::agent_core::runner::flags::resolve_flag_set_by_id;
use sb_engine::agent_core::runner::runner_factory::{
    AgentCoreHooks, RunnerHostOrchestrator, select_agent_runner,
};
use sb_engine::agents::orchestrator_supervisor_budget::supervisor_run_budget;
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_kernel::agent_core::runner::agent_runner::RunnerMode;
use sb_log::get_log_ring_buffer;
use sb_replay::{Outcome, assert_replay};

/// A member that is there: the fixture writes `undefined` as a `$js` object.
fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key).filter(|v| {
        v.get("$js")
            .and_then(Value::as_str)
            .is_none_or(|k| *k != "undefined")
    })
}

fn number(v: &Value, key: &str) -> f64 {
    get(v, key).and_then(Value::as_number).unwrap()
}

fn flag(v: &Value, key: &str) -> bool {
    get(v, key).and_then(Value::as_bool).unwrap()
}

/// `J`: a non-finite number is written as its name.
fn num(n: f64) -> Value {
    if n.is_finite() {
        Value::Number(n)
    } else if n.is_nan() {
        "NaN".into()
    } else if n > 0.0 {
        "Infinity".into()
    } else {
        "-Infinity".into()
    }
}

fn json(v: &Value) -> String {
    stringify(v).unwrap()
}

type Calls = Rc<RefCell<Vec<&'static str>>>;

struct Manager {
    calls: Calls,
    given: Value,
}

impl BudgetManagerView for Manager {
    fn interactive_token_budget(&self) -> Result<Option<f64>, AppError> {
        self.calls.borrow_mut().push("config");
        Ok(get(&self.given, "config")
            .and_then(|c| get(c, "interactiveTokenBudget"))
            .and_then(Value::as_number))
    }

    fn snapshot(&self) -> Result<Option<BudgetSnapshotLike>, AppError> {
        self.calls.borrow_mut().push("snapshot");
        Ok(get(&self.given, "snapshot").map(|s| {
            let global = get(s, "global").unwrap();
            let window = |key| {
                let w = get(global, key).unwrap();
                UsageWindow {
                    used_usd: number(w, "usedUsd"),
                    limit_usd: number(w, "limitUsd"),
                }
            };
            BudgetSnapshotLike {
                daily: window("daily"),
                monthly: window("monthly"),
                estimates: get(s, "estimates").map(|e| EstimateTotals {
                    outstanding_usd: number(e, "outstandingUsd"),
                    reconciled_usd: get(e, "reconciledUsd").and_then(Value::as_number),
                }),
            }
        }))
    }
}

fn source(input: &Value, calls: &Calls) -> BudgetManagerSource {
    let manager: Option<Rc<dyn BudgetManagerView>> = match get(input, "manager") {
        Some(Value::Null) | None => None,
        Some(given) => Some(Rc::new(Manager {
            calls: calls.clone(),
            given: given.clone(),
        })),
    };
    let calls = calls.clone();
    Rc::new(move || {
        calls.borrow_mut().push("get");
        manager.clone()
    })
}

fn logs(mark: &str) -> String {
    let all = get_log_ring_buffer();
    let from = all.iter().rposition(|e| e.message == *mark).unwrap() + 1;
    all[from..]
        .iter()
        .map(|e| {
            format!(
                "{}|{}|{}",
                e.level.name(),
                e.message.to_string_lossy(),
                json(&Value::Object(e.meta.clone().unwrap_or_default()))
            )
        })
        .collect::<Vec<_>>()
        .join(";")
}

fn list(lines: Vec<String>) -> Value {
    Value::Array(lines.iter().map(|l| l.as_str().into()).collect())
}

fn budget(input: &Value, case: &str) -> Value {
    let task = get(input, "task").unwrap();
    let completed = number(input, "completed");
    let mut out = Vec::new();
    let mut run = |name: &str, f: &dyn Fn(&BudgetDeps) -> Value| {
        let calls: Calls = Rc::default();
        let deps = BudgetDeps {
            unified_budget_manager: source(input, &calls),
            task_config: TaskConfig {
                concurrency_limit: 1.0,
                message_burst_window_ms: 0.0,
                message_burst_max_messages: 1.0,
                interactive_max_iterations: number(task, "interactiveMaxIterations"),
                interactive_token_budget: number(task, "interactiveTokenBudget"),
                background_epoch_max_iterations: number(task, "backgroundEpochMaxIterations"),
                background_auto_continue: flag(task, "backgroundAutoContinue"),
                interactive_auto_continue: flag(task, "interactiveAutoContinue"),
                background_max_epochs: number(task, "backgroundMaxEpochs"),
            },
            max_iterations: get(input, "maxIterations").and_then(Value::as_number),
            stream_initial_timeout_ms: number(input, "initial"),
            stream_stall_timeout_ms: number(input, "stall"),
        };
        let mark = format!("{case} {name}");
        let _ = sb_log::get_logger_safe().debug(mark.as_str(), None);
        let value = json(&f(&deps));
        out.push(format!(
            "{name} {value} {} {}",
            calls.borrow().join(","),
            logs(&mark)
        ));
    };
    run("live", &|d| {
        num(get_live_interactive_token_budget(d).unwrap())
    });
    run("cap", &|d| num(resolve_live_output_token_cap(d).unwrap()));
    run("cost", &|d| {
        num(resolve_live_cost_cap_usd(&d.unified_budget_manager).unwrap())
    });
    run("unreserved", &|d| {
        num(resolve_unreserved_cost_cap_usd(&d.unified_budget_manager).unwrap())
    });
    run("seed", &|d| {
        let seed = build_policy_seed(d).unwrap();
        let mut o = Object::new();
        for (key, value) in [
            ("streamInitialTimeoutMs", seed.stream_initial_timeout_ms),
            ("streamStallTimeoutMs", seed.stream_stall_timeout_ms),
            ("providerFirstResponseMs", seed.provider_first_response_ms),
            ("taskInactivityMs", seed.task_inactivity_ms),
            (
                "minInactivityOverStreamRatio",
                seed.min_inactivity_over_stream_ratio,
            ),
            ("outputTokenCap", seed.output_token_cap),
            ("costCapUsd", seed.cost_cap_usd),
        ] {
            o.insert(key, num(value));
        }
        assert_eq!(seed.task_hard_ms, None);
        Value::Object(o)
    });
    run("limit", &|d| num(get_interactive_iteration_limit(d)));
    run("epochLimit", &|d| {
        num(get_background_epoch_iteration_limit(d))
    });
    run("interactiveOn", &|d| {
        Value::Bool(can_auto_continue_interactive_epoch(d, completed))
    });
    run("backgroundOn", &|d| {
        Value::Bool(can_auto_continue_background_epoch(d, completed))
    });
    list(out)
}

fn supervisor(input: &Value) -> Value {
    let calls: Calls = Rc::default();
    let scope = supervisor_run_budget(source(input, &calls));
    let Some(Value::Array(spends)) = get(input, "spends") else {
        panic!("spends");
    };
    let mut out = Vec::new();
    for usd in spends {
        let cost_usd = usd.as_number();
        let lines = scope
            .within(|budget| {
                let before = json(&Value::Array(vec![
                    num(budget.remaining_cost_usd()),
                    num(budget.remaining_output_tokens()),
                ]));
                budget.debit(TokenUsage {
                    input_tokens: 1.0,
                    output_tokens: 2.0,
                    cost_usd,
                });
                let after = json(&Value::Array(vec![
                    num(budget.remaining_cost_usd()),
                    num(budget.spent_output_tokens()),
                ]));
                [before, after]
            })
            .unwrap();
        out.extend(lines);
        out.push(calls.borrow().join(","));
    }
    list(out)
}

struct NoHooks;

impl RunnerHostOrchestrator for NoHooks {
    fn agent_core_hooks(&self) -> Option<&dyn AgentCoreHooks> {
        None
    }
}

fn play(op: &str, input: &Value, case: &str) -> Outcome {
    match op {
        "budget" => Outcome::Ok(budget(input, case)),
        "supervisor" => Outcome::Ok(supervisor(input)),
        "flags" => {
            let id = get(input, "id")
                .and_then(Value::as_str)
                .map(JsString::to_string_lossy);
            match resolve_flag_set_by_id(id.as_deref()) {
                Ok(set) => Outcome::Ok(Value::Array(vec![
                    set.id.into(),
                    Value::Bool(set.capability_registry),
                    Value::Bool(set.stream_visible_tokens),
                ])),
                Err(e) => Outcome::error("Error", e.to_string()),
            }
        }
        "factory" => {
            let mode = match get(input, "mode")
                .and_then(Value::as_str)
                .map(JsString::to_string_lossy)
                .as_deref()
            {
                Some("interactive") => RunnerMode::Interactive,
                Some("background") => RunnerMode::Background,
                Some("worker") => RunnerMode::Worker,
                _ => RunnerMode::SupervisorNode,
            };
            match select_agent_runner(&NoHooks, mode) {
                Ok(_) => Outcome::Ok(Value::Null),
                Err(e) => Outcome::error(e.name, e.message),
            }
        }
        other => panic!("unknown op {other}"),
    }
}

#[test]
fn surfaces_replay() {
    let dir = tempfile::tempdir().unwrap();
    sb_log::logger::create_logger_with_console(
        "debug",
        &dir.path().join("surfaces.log").to_string_lossy(),
        Box::new(std::io::sink()),
    )
    .unwrap();
    let mut paths = vec![
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/sb-engine/W7-ENG1/surfaces.json"),
    ];
    if let Some(dir) = std::env::var_os("SB_HELD_OUT_ENG1") {
        paths.push(PathBuf::from(dir).join("surfaces.json"));
    }
    for path in paths {
        let report = assert_replay(&path, |case| play(&case.op, &case.input, &case.name));
        println!("{}: {report}", path.display());
    }
}
