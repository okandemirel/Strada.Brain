//! `src/supervisor/supervisor-verification-verdicts.test.ts`: a node verification's pass or fail
//! is filed for the model that did the node's work.
#![allow(clippy::unwrap_used, clippy::float_cmp)]

mod sup1_support;

use std::rc::Rc;

use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionRole, ExecutionTrace, ExecutionTraceSource, TaskClassification,
    TaskComplexity, TaskCriticality, TaskType,
};
use sb_contracts::supervisor::supervisor_types::{FileChange, NodeResult};
use sb_orchestrate::supervisor::node_scope::supervisor_node_run_id;
use sb_providers::agents::providers::selection::model_roster::ModelRosterStore;
use sb_providers::agents::providers::selection::model_verdicts::{
    ModelVerdicts, install_model_verdicts, note_model_trace,
};
use sup1_support::verifier::*;
use sup1_support::*;

fn verdicts() -> Rc<ModelVerdicts> {
    let roster =
        Rc::new(ModelRosterStore::new(sb_sqlite::Db::spawn().unwrap(), ":memory:").unwrap());
    Rc::new(ModelVerdicts::new(
        roster,
        Box::new(|_| true),
        Rc::new(|| 1_000.0),
    ))
}

/// The worker's trace under the node's run id, then the real verifier answering `reply`.
async fn verified_node(
    verdicts: &ModelVerdicts,
    model: &str,
    reply: &'static str,
    artifacts: Vec<FileChange>,
) -> Option<(f64, f64)> {
    let node_id = format!("node-{model}");
    let mut context = chat_context();
    context.envelope.task_run_id = Some("task-1".to_string());
    note_model_trace(&ExecutionTrace {
        provider: "claude".to_string(),
        model: Some(model.to_string()),
        model_unconfirmed: None,
        role: ExecutionRole::Executor,
        phase: ExecutionPhase::Executing,
        source: ExecutionTraceSource::SupervisorStrategy,
        reason: "r".to_string(),
        task: TaskClassification {
            r#type: TaskType::Debugging,
            complexity: TaskComplexity::Moderate,
            criticality: TaskCriticality::Medium,
        },
        timestamp: 1_000.0,
        identity_key: None,
        chat_id: None,
        task_run_id: Some(supervisor_node_run_id(Some("task-1"), "chat-1", &node_id)),
    });
    let reviewer = Reviewer::new("OpenAI", false, says(reply));
    let verify = verifier(
        Manager {
            available: vec![("openai", "judge-1")],
            builds: Some(("openai", reviewer)),
            any_name: true,
            ..Manager::default()
        },
        Some(false),
    );
    let node = NodeResult {
        node_id,
        artifacts,
        model: model.to_string(),
        ..worker_node()
    };
    verify(node, context).await.unwrap();
    let records = verdicts.records().unwrap();
    let record = records.iter().find(|r| r.model == model)?;
    record.kind("debugging").map(|k| (k.successes, k.n))
}

#[test]
fn files_an_approval_as_a_success_and_a_rejection_as_a_failure() {
    run(async {
        let verdicts = verdicts();
        let _uninstall = install_model_verdicts(verdicts.clone());
        let passes = verified_node(&verdicts, "passes", r#"{"verdict":"approve"}"#, Vec::new());
        assert_eq!(passes.await, Some((1.0, 1.0)));
        let reply = r#"{"verdict":"reject","issues":["the method is missing"]}"#;
        let fails = verified_node(&verdicts, "fails", reply, Vec::new());
        assert_eq!(fails.await, Some((0.0, 1.0)));
    });
}

#[test]
fn files_nothing_for_a_flag_an_unanswered_check_or_a_rejection_of_the_report_alone() {
    run(async {
        let verdicts = verdicts();
        let _uninstall = install_model_verdicts(verdicts.clone());
        let reply = r#"{"verdict":"flag_issues","issues":["naming"]}"#;
        let flagged = verified_node(&verdicts, "flagged", reply, Vec::new());
        assert_eq!(flagged.await, None);
        let silent = verified_node(&verdicts, "silent", "", Vec::new());
        assert_eq!(silent.await, None);
        let reply =
            r#"{"verdict":"reject","issues":["Task output incomplete: only meta-statement"]}"#;
        let report = verified_node(&verdicts, "report-only", reply, vec![change("a.cs")]);
        assert_eq!(report.await, None);
    });
}
