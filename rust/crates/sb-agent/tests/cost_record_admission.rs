//! What the shell hands the supervisor: a worker's usage sink and the plan calls' sink. A cost
//! record that fails comes back from both.

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::*;
use sb_agent::agents::orchestrator::{Orchestrator, SupervisorAdmissionRequest};
use sb_contracts::AppError;
use sb_contracts::agents::providers::billed_call::ServedUsage;
use sb_contracts::agents::providers::provider_core_interface::TokenUsage;
use sb_contracts::agents::supervisor::supervisor_types::WorkerUsageEvent;
use sb_contracts::goals::types::GoalTree;
use sb_contracts::supervisor::supervisor_types::{SupervisorContext, SupervisorResult};
use sb_contracts::traits::NodeSupervisor;
use sb_js::JsString;

/// A sink's name and what it answered.
type Answer = (&'static str, Result<(), String>);

/// Stands in for the brain: it reports one worker's cost and one plan call's cost, and keeps what
/// each sink answered.
#[derive(Clone, Default)]
struct Brain {
    answered: Rc<RefCell<Vec<Answer>>>,
}

#[async_trait::async_trait(?Send)]
impl NodeSupervisor for Brain {
    fn should_execute(&self, _: String, _: Option<GoalTree>) -> Result<bool, AppError> {
        Ok(true)
    }
    async fn execute(
        &self,
        _: String,
        context: SupervisorContext,
    ) -> Result<Option<SupervisorResult>, AppError> {
        let worker = (context.envelope.on_usage.unwrap())(WorkerUsageEvent {
            provider: "worker".to_owned(),
            model: None,
            input_tokens: 10.0,
            output_tokens: 5.0,
            cache_creation_input_tokens: None,
            cache_read_input_tokens: None,
        });
        let planning = (context.on_planning_usage.unwrap())(ServedUsage {
            provider: "planner".to_owned(),
            model: None,
            usage: TokenUsage {
                input_tokens: 10.0,
                output_tokens: 5.0,
                total_tokens: 15.0,
                ..TokenUsage::default()
            },
        });
        self.answered.borrow_mut().extend([
            ("worker", worker.map_err(|e| e.message)),
            ("planning", planning.map_err(|e| e.message)),
        ]);
        Ok(None)
    }
}

#[test]
fn a_cost_the_run_cannot_record_comes_back_from_the_workers_sink_and_the_plan_calls_sink() {
    let dir = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/admission.log", dir.path())).unwrap();
    sb_rt::run(async {
        let brain = Brain::default();
        let mut opts = options(
            Rc::new(Providers(Scripted::silent())),
            Vec::new(),
            Rc::default(),
            "/tmp/test-project",
        );
        opts.supervisor_brain = Some(Rc::new(brain.clone()));
        let o = Orchestrator::new(opts).unwrap();

        o.evaluate_supervisor_admission(SupervisorAdmissionRequest {
            // Long enough for the classifier to call it complex.
            prompt: JsString::from(
                "Import recipes from three file formats, which spans the authentication module, \
                 the database schema, the integration tests and the end to end checks",
            ),
            chat_id: "chat-1".to_owned(),
            channel_type: Some("web".to_owned()),
            on_usage: Some(Rc::new(|_| Err(AppError::new("database is locked")))),
            ..SupervisorAdmissionRequest::default()
        })
        .await
        .unwrap();

        let locked = || Err("database is locked".to_owned());
        assert_eq!(
            *brain.answered.borrow(),
            [("worker", locked()), ("planning", locked())]
        );
    })
    .unwrap();
}
