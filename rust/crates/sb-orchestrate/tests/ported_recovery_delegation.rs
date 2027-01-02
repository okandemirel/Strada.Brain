//! `agents/orchestrator-intervention-pipeline.parent-run.test.ts`: loop recovery's delegate runs
//! inside the run that called it. A parent orchestrator under the real runner, the real delegation
//! tool and manager, the delegate's own orchestrator and runner, and the real metrics storage;
//! only the model is scripted. The parent answers without ever using a tool of its own, which is
//! what makes its loop recovery delegate a review.
//!
//! The original also records, through a spy, that the delegation was chosen in the executing
//! phase; nothing here can spy on that choice.
#![allow(clippy::unwrap_used)]

mod delt1_runs;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use delt1_runs::{Model, Rig, Say, Tool, answer, js, read_only, root_orchestrator, run};
use sb_contracts::AppError;
use sb_contracts::agent_core::events::agent_event::ProgressInput;
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_kernel::agent_core::runner::agent_runner::{AgentRunRequest, IOStrategy, RunnerMode};
use sb_orchestrate::agents::multi::delegation::delegation_tool::{
    DelegationParent, Delegator, create_delegation_tools,
};
use sb_records::metrics::metrics_recorder::MetricsRecorder;
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_records::metrics::metrics_types::{CompletionStatus, MetricsFilter, TaskMetric, TaskType};
use sb_rt::{AbortController, AbortReason, AbortSignal, Task, sleep, start};

const PROJECT: &str = "weather-station";

#[derive(Default)]
struct Script {
    parent_calls: Cell<usize>,
    delegate_calls: Cell<usize>,
    delegate_tool_ran: Cell<bool>,
}

struct Quiet(AbortSignal);

impl IOStrategy for Quiet {
    fn mode(&self) -> RunnerMode {
        RunnerMode::Background
    }
    fn on_event(&self, _: ProgressInput) -> Result<(), sb_rt::Thrown> {
        Ok(())
    }
    fn deliver_final(&self, _: &sb_js::JsString, _: &AgentState) -> Result<(), sb_rt::Thrown> {
        Ok(())
    }
    fn external_signal(&self) -> AbortSignal {
        self.0.clone()
    }
}

struct Case {
    rig: Rig,
    model: Rc<Model>,
    script: Rc<Script>,
    storage: Rc<MetricsStorage>,
}

/// Settles when the delegate's held call has begun; `release` lets it go.
#[derive(Clone)]
struct Hold {
    started: Task<()>,
    released: Task<Result<(), AppError>>,
}

impl Case {
    fn new(hold: Option<Hold>) -> Self {
        let rig = Rig::new(PROJECT);
        let script = Rc::new(Script::default());
        let seen = script.clone();
        let model = Model::new(move |call, _| {
            let delegate = is_delegate(call);
            if !delegate {
                seen.parent_calls.set(seen.parent_calls.get() + 1);
                return if seen.parent_calls.get() == 1 {
                    Say::Tool("anemometer_read", r#"{"station":"north"}"#.to_owned())
                } else {
                    Say::Text("The north anemometer reads 12 knots.")
                };
            }
            if seen.delegate_tool_ran.get() {
                Say::Text("The north anemometer reads 12 knots.")
            } else {
                Say::Tool("anemometer_read", r#"{"station":"north"}"#.to_owned())
            }
        });
        let counted = script.clone();
        model.set_gate(move |call, options| {
            if !is_delegate(call) {
                return None;
            }
            counted.delegate_calls.set(counted.delegate_calls.get() + 1);
            let hold = hold.clone().filter(|_| counted.delegate_calls.get() == 1)?;
            hold.started.settle(());
            // As a real provider does: the request is dropped when the call's signal aborts.
            let held = hold.released.clone();
            let signal = options.signal.clone();
            if let Some(signal) = signal {
                let aborted = held.clone();
                let drop_it = move |_: &AbortReason| {
                    aborted.settle(Err(AppError::new("Request aborted")));
                    Ok(())
                };
                if let Some(reason) = signal.reason() {
                    drop_it(&reason).unwrap();
                } else {
                    signal.add_listener(drop_it);
                }
            }
            Some(Box::pin(async move { held.await }))
        });
        let storage = Rc::new(MetricsStorage::new(rig.db.clone(), rig.path("metrics.db")));
        storage.initialize().unwrap();
        Case {
            rig,
            model,
            script,
            storage,
        }
    }

    async fn run_parent(&self, signal: AbortSignal) {
        let ran = self.script.clone();
        let anemometer: Rc<dyn ITool> = Tool::new(
            "anemometer_read",
            "Read a weather station's anemometer.",
            r#"{"type":"object","properties":{"station":{"type":"string"}}}"#,
            move |_, _| {
                ran.delegate_tool_ran.set(true);
                answer("north: 12 knots".to_owned())
            },
        );
        let mut shared = delt1_runs::hooks_off();
        shared.metrics_recorder = Some(Rc::new(MetricsRecorder::new(self.storage.clone())));
        let mut setup = self.rig.setup(PROJECT, &self.model);
        setup.parent_tools = vec![anemometer];
        setup.metadata = Rc::new(RefCell::new(read_only(&["anemometer_read"])));
        setup.shared = shared.clone();
        let manager: Rc<dyn Delegator> = self.rig.manager(setup);
        let tools: Vec<Rc<dyn ITool>> = create_delegation_tools(
            &delt1_runs::types("code_review", 10.0),
            &manager,
            &DelegationParent::Id("parent-001".to_owned()),
            0.0,
            2.0,
        )
        .into_iter()
        .map(|tool| tool as Rc<dyn ITool>)
        .collect();
        let parent = root_orchestrator(
            &self.model,
            &self.rig.path(PROJECT),
            tools,
            Default::default(),
            &shared,
        );
        let shell = sb_agent::agents::orchestrator::EngineShell(parent.clone());
        let runner = sb_engine::agent_core::runner::runner_factory::select_agent_runner(
            &shell,
            RunnerMode::Background,
        )
        .unwrap();
        let request = AgentRunRequest {
            prompt: js("Check the north anemometer."),
            chat_id: "parent-chat".to_owned(),
            channel_type: "cli".to_owned(),
            conversation_id: None,
            user_id: Some("user-1".to_owned()),
            instinct_owner: None,
            task_run_id: None,
            attachments: None,
            user_content: None,
            assigned_provider: None,
            assigned_model: None,
            parent_metric_id: None,
            workspace_lease: None,
            workspace_lease_retained: None,
            workspace_policy: None,
            supervisor_mode: None,
            goal_context: None,
            monitor_scope: None,
            worker_mode: None,
            on_usage: None,
            interactive_session: None,
            max_epochs: Some(1.0),
            parent_clock_view: None,
            child_budget: None,
        };
        // The original lets the run's own end decide; a cancelled run may end in an error.
        let _ = start(runner.run(request, Rc::new(Quiet(signal)))).await;
        parent.dispose().await;
    }

    fn rows(&self) -> Vec<TaskMetric> {
        self.storage
            .get_task_metrics(&MetricsFilter::default())
            .unwrap()
    }
}

fn is_delegate(call: &delt1_runs::Call) -> bool {
    call.transcript()
        .contains("specialized sub-agent for code review")
        && !call.tools.iter().any(|tool| tool.starts_with("delegate_"))
}

#[test]
fn records_the_recovery_delegates_task_metric_as_a_subtask_of_the_run_that_looped() {
    run(async || {
        let case = Case::new(None);
        case.run_parent(AbortController::new().signal().clone())
            .await;

        assert!(
            case.script.delegate_tool_ran.get(),
            "loop recovery never ran its delegate"
        );
        let rows = case.rows();
        let parents: Vec<_> = rows
            .iter()
            .filter(|r| r.session_id == "parent-chat")
            .collect();
        assert_eq!(parents.len(), 1);
        assert_eq!(parents[0].task_type, TaskType::Background);
        assert_eq!(parents[0].parent_task_id, None);
        let delegated: Vec<_> = rows
            .iter()
            .filter(|r| r.session_id.starts_with("delegation-"))
            .collect();
        assert_eq!(delegated.len(), 1);
        assert_eq!(delegated[0].task_type, TaskType::Subtask);
        assert_eq!(delegated[0].parent_task_id, Some(parents[0].id.clone()));
        assert_eq!(delegated[0].completion_status, CompletionStatus::Success);
        // Loop recovery's brief, not a delegation the model asked for.
        assert!(
            delegated[0]
                .task_description
                .to_string_lossy()
                .contains("Task: Review the touched files"),
            "{:?}",
            delegated[0].task_description
        );
    });
}

#[test]
fn stops_the_recovery_delegate_when_the_run_is_cancelled_before_it_can_act() {
    run(async || {
        let hold = Hold {
            started: Task::pending(),
            released: Task::pending(),
        };
        let case = Rc::new(Case::new(Some(hold.clone())));
        let cancel = AbortController::new();
        // Without the run's signal nothing would ever stop the delegate: let it go after a while
        // so the run can still end, and the test sees what the delegate did once it was let go.
        let released = hold.released.clone();
        let let_go = sb_rt::set_timeout(1_500.0, move || released.settle(Ok(())));
        let (running, signal) = (case.clone(), cancel.signal().clone());
        let parent = start(async move { running.run_parent(signal).await });
        hold.started.clone().await;
        cancel.abort(AbortReason::Aborted);
        parent.await;
        hold.released.settle(Ok(()));
        // Give a delegate that was not stopped every chance to act on the released call.
        sleep(50.0).await;
        let_go.clear();

        assert_eq!(
            case.script.delegate_calls.get(),
            1,
            "the delegate asked its model again after the cancel"
        );
        assert!(
            !case.script.delegate_tool_ran.get(),
            "the delegate ran its tool after the run was cancelled"
        );
        assert!(
            case.rows()
                .iter()
                .filter(|r| r.session_id.starts_with("delegation-"))
                .all(|r| r.completion_status != CompletionStatus::Success),
            "{:?}",
            case.rows()
        );
    });
}
