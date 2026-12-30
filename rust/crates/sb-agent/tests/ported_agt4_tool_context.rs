//! `tools/vault-search-lease.test.ts`: the case about the orchestrator's tool context.

#![allow(clippy::unwrap_used, clippy::unimplemented)]

mod ag2_turns_support;

use std::cell::RefCell;
use std::rc::Rc;

use ag2_turns_support::*;
use sb_agent::agents::orchestrator::Orchestrator;
use sb_contracts::AppError;
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{Object, Value};
use sb_replay::TempDir;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::ToolExecutionOptions;

/// A tool that records its context.
#[derive(Default)]
struct Probe(RefCell<Vec<(String, Option<String>)>>);

#[async_trait::async_trait(?Send)]
impl IToolBase for Probe {
    fn name(&self) -> String {
        "probe_tool".to_owned()
    }
    fn description(&self) -> String {
        "records its context".to_owned()
    }
    fn input_schema(&self) -> Object {
        let mut schema = Object::new();
        schema.insert("type", Value::from("object"));
        schema.insert("properties", Value::Object(Object::new()));
        schema
    }
    async fn execute(
        &self,
        _: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        self.0
            .borrow_mut()
            .push((context.project_path, context.source_project_path));
        Ok(ToolExecutionResult {
            content: js("ok"),
            is_error: Some(false),
            metadata: None,
        })
    }
}

impl ITool for Probe {}

struct Lease(String);

#[async_trait::async_trait(?Send)]
impl WorkspaceLease for Lease {
    fn id(&self) -> String {
        "lease".to_owned()
    }
    fn kind(&self) -> WorkspaceLeaseKind {
        WorkspaceLeaseKind::TempCopy
    }
    fn source_root(&self) -> String {
        String::new()
    }
    fn lease_root(&self) -> String {
        self.0.clone()
    }
    fn path(&self) -> String {
        self.0.clone()
    }
    fn label(&self) -> Option<String> {
        None
    }
    fn worker_id(&self) -> Option<String> {
        None
    }
    fn created_at(&self) -> f64 {
        0.0
    }
    async fn commit(&self) -> Result<WorkspaceCommitResult, AppError> {
        Err(AppError::new("no lease is committed"))
    }
    async fn release(&self) -> Result<(), AppError> {
        Ok(())
    }
}

#[test]
fn puts_source_project_path_in_the_tool_context_even_under_a_lease() {
    run(async {
        let project = TempDir::new().unwrap();
        let lease = TempDir::new().unwrap();
        let probe: Rc<Probe> = Rc::default();
        let model = Model::new(queued(Vec::new(), None));
        let channel: Rc<Chan> = Rc::default();
        let tools: Vec<Rc<dyn ITool>> = vec![probe.clone()];
        let orch = Orchestrator::new(options(&model, tools, &channel, &project.path())).unwrap();
        let input = Value::Object(Object::new());
        orch.execute_tool_calls_for_tests(
            "test-chat",
            vec![call("c1", "probe_tool", input)],
            // The original passes `mode: "auto"`, which is none of the three modes.
            ToolExecutionOptions {
                workspace_lease: Some(Rc::new(Lease(lease.path()))),
                ..ToolExecutionOptions::default()
            },
        )
        .await
        .unwrap();

        let seen = probe.0.borrow();
        assert_eq!(seen.len(), 1, "the probe tool never ran");
        assert_eq!(seen[0].0, lease.path());
        assert_eq!(seen[0].1, Some(project.path()));
        drop(seen);
        orch.dispose().await;
    });
}
