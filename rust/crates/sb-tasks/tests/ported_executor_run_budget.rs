//! `src/tasks/background-executor.run-budget.test.ts`: a task submitted from inside a run does
//! not spend that run's Budget. The executor and the accounting funnel are the real ones; the
//! orchestrator and the runner are scripted. Alone in its binary: it counts a log line.

#![allow(clippy::unwrap_used)]

mod executor_fakes;

use std::cell::RefCell;
use std::rc::Rc;

use executor_fakes::{Fake, advance, logger, options, virtual_run, with};
use sb_agent::agents::orchestrator::{
    SupervisorAdmissionDecision, SupervisorAdmissionReason, SupervisorAdmissionRequest,
};
use sb_contracts::agent_core::control::budget::Budget;
use sb_contracts::agents::providers::provider_core_interface::TokenUsage;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::tasks::orchestrator_contract::IOrchestrator;
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::engine::accounting::{
    AccountingDeps, MetricsRecording, PhaseRecorder, record_provider_usage,
};
use sb_engine::agent_core::engine::engine_deps::RoutingContextSource;
use sb_engine::agent_core::runner::agent_runner::{
    AgentRunRequest, AgentRunResult, AgentRunner, IOStrategy, RunnerMode, TerminalStatus,
};
use sb_kernel::agent_core::control::budget::create_budget;
use sb_kernel::agent_core::control::budget_scope::{
    UNSCOPED_DEBIT_LOG, run_budget, with_run_budget,
};
use sb_kernel::agent_core::routing::task_classifier::TaskClassifier;
use sb_providers::agents::providers::selection::model_selector::{ActiveInfo, PickedProviders};
use sb_rt::AbortController;
use sb_tasks::tasks::background_executor::{
    BackgroundExecutor, RunnerSource, SupervisorAdmitter, admission_hook,
};
use sb_turn::agents::orchestrator_supervisor_routing::accounting::{
    UsageMetrics, UsageRateLimiter,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::{
    RoutingProviders, SupervisorRoutingContext,
};

/// `{ getSupervisorRoutingContext: () => ({}) }`.
struct Deps;

impl PickedProviders for Deps {
    fn get_active_info(&self, _: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(None)
    }
}

impl RoutingProviders for Deps {
    fn get_provider(&self, _: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Err(AppError::new("no provider"))
    }
}

impl RoutingContextSource for Deps {
    fn get_supervisor_routing_context(&self) -> SupervisorRoutingContext {
        SupervisorRoutingContext {
            provider_manager: Rc::new(Deps),
            provider_router: None,
            model_intelligence: None,
            metrics: None,
            rate_limiter: None,
            task_classifier: Rc::new(TaskClassifier),
            health: executor_fakes::health(),
        }
    }
}

impl AccountingDeps for Deps {
    fn resolve_task_run_id(&self, _: Option<&str>, explicit: Option<&str>) -> Option<String> {
        explicit.map(str::to_owned)
    }
    fn provider_router(&self) -> Option<Rc<dyn PhaseRecorder>> {
        None
    }
    fn metrics_recorder(&self) -> Option<Rc<dyn MetricsRecording>> {
        None
    }
    fn metrics(&self) -> Option<Rc<dyn UsageMetrics>> {
        None
    }
    fn rate_limiter(&self) -> Option<Rc<dyn UsageRateLimiter>> {
        None
    }
}

/// Task run id and the Budget admission saw for it.
type Seen = Rc<RefCell<Vec<(String, Option<Rc<dyn Budget>>)>>>;

struct Admitter(Seen);

impl SupervisorAdmitter for Admitter {
    fn evaluate_supervisor_admission(
        &self,
        params: SupervisorAdmissionRequest,
    ) -> LocalFuture<'static, Result<SupervisorAdmissionDecision, AppError>> {
        let seen = self.0.clone();
        Box::pin(async move {
            let id = params.task_run_id.unwrap_or_default();
            seen.borrow_mut().push((id.clone(), run_budget()));
            // What admission records before any run of the task is open.
            if id == "task_handed_off" {
                let grounding = TokenUsage {
                    input_tokens: 3_000.0,
                    output_tokens: 500.0,
                    total_tokens: 3_500.0,
                    cache_creation_input_tokens: None,
                    cache_read_input_tokens: None,
                    cache_read_field: None,
                };
                record_provider_usage(&Deps, "claude", Some(&grounding), None, None)?;
            }
            Ok(SupervisorAdmissionDecision::DirectWorker(
                SupervisorAdmissionReason::LowComplexity,
            ))
        })
    }
}

struct Orchestrator(Seen);

impl IOrchestrator for Orchestrator {
    fn create_agent_core_port(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no port"))
    }
    fn get_agent_core_clock(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no clock"))
    }
    fn supervisor_admission(&self) -> Option<Rc<dyn std::any::Any>> {
        Some(admission_hook(Rc::new(Admitter(self.0.clone()))))
    }
}

#[derive(Clone)]
struct Runner {
    executor: Rc<RefCell<Option<BackgroundExecutor>>>,
    submitter: Rc<dyn Budget>,
}

impl RunnerSource for Runner {
    fn select(
        &self,
        _: &Rc<dyn IOrchestrator>,
        _: RunnerMode,
    ) -> Result<Rc<dyn AgentRunner>, AppError> {
        Ok(Rc::new(self.clone()))
    }
}

impl AgentRunner for Runner {
    fn run(
        &self,
        request: AgentRunRequest,
        _: Rc<dyn IOStrategy>,
    ) -> LocalFuture<'static, Result<AgentRunResult, AppError>> {
        let me = self.clone();
        Box::pin(async move {
            if request.task_run_id.as_deref() == Some("task_submitter") {
                // Inside the submitting run's scope, as reflection's goal hand-off is.
                let executor = me.executor.borrow().clone().unwrap();
                with_run_budget(Some(me.submitter.clone()), || {
                    executor.enqueue(
                        task("task_handed_off", "chat2"),
                        AbortController::new().signal().clone(),
                        Rc::new(|_| Ok(())),
                    )
                })?;
            }
            Ok(AgentRunResult {
                status: TerminalStatus::Completed,
                final_text: "done".into(),
                final_summary: "done".into(),
                reason: None,
                provider: "mock".into(),
                model: None,
                catalog_version: "mock:default".into(),
                assignment_version: 0.0,
                workspace_id: None,
                touched_files: Vec::new(),
                tool_trace: Vec::new(),
                verification_results: Vec::new(),
                review_findings: Vec::new(),
                artifacts: Vec::new(),
                usage: None,
                terminal_state: None,
                cancel_reason: None,
            })
        })
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

fn task(id: &str, chat: &str) -> Task {
    with(id, |t| {
        t.chat_id = chat.to_owned();
        t.title = id.into();
        t.status = TaskStatus::Pending;
        t.prompt = "Summarise the tide gauge readings".into();
        t.origin = None;
    })
}

#[test]
fn a_call_the_handed_off_task_records_before_its_own_run_opens_is_not_debited_from_the_submitters_run()
 {
    virtual_run(async {
        let submitter = create_budget(1_000_000.0, 1_000.0, None);
        let seen: Seen = Rc::default();
        let held: Rc<RefCell<Option<BackgroundExecutor>>> = Rc::default();
        let mut opts = options(Rc::new(Orchestrator(seen.clone())));
        opts.concurrency_limit = Some(2.0);
        opts.runners = Some(Rc::new(Runner {
            executor: held.clone(),
            submitter: submitter.clone(),
        }));
        let executor = BackgroundExecutor::new(opts);
        *held.borrow_mut() = Some(executor.clone());
        let manager = Fake::new(Vec::new());
        executor.set_task_manager(manager.clone());

        executor
            .enqueue(
                task("task_submitter", "chat1"),
                AbortController::new().signal().clone(),
                Rc::new(|_| Ok(())),
            )
            .unwrap();
        for _ in 0..50 {
            if manager.count("complete") == 2 {
                break;
            }
            advance(100.0).await;
        }
        assert_eq!(manager.count("complete"), 2);

        let seen = seen.borrow();
        let handed_off = seen.iter().find(|(id, _)| id == "task_handed_off");
        assert!(
            handed_off.is_some(),
            "the handed-off task never reached admission"
        );
        assert!(
            handed_off.is_some_and(|(_, budget)| budget.is_none()),
            "the handed-off task started inside the submitter's run Budget"
        );
        assert_eq!(
            submitter.spent_output_tokens(),
            0.0,
            "the handed-off task's call was debited from the run that submitted it"
        );
        assert_eq!(submitter.input_tokens_seen(), 0.0);
        // The call had no run's Budget in scope, and the log says so instead of hiding it.
        let written = std::fs::read_to_string(logger()).unwrap();
        let unscoped = written
            .lines()
            .map(|line| sb_js::json::parse(line).unwrap())
            .filter(|line| {
                line.get("message")
                    .and_then(|m| m.as_str())
                    .is_some_and(|m| *m == UNSCOPED_DEBIT_LOG)
            })
            .count();
        assert_eq!(unscoped, 1, "{written}");
        *held.borrow_mut() = None;
    });
}
