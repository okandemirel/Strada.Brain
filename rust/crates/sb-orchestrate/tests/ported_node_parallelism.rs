//! `src/supervisor/node-parallelism.test.ts`.
#![allow(clippy::unwrap_used, clippy::float_cmp)]

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_contracts::agents::supervisor::supervisor_types::NodeWorkspaces;
use sb_contracts::supervisor::supervisor_types::SupervisorContext;
use sb_orchestrate::supervisor::supervisor_brain::node_parallelism;

struct Lease;

#[async_trait::async_trait(?Send)]
impl WorkspaceLease for Lease {
    fn id(&self) -> String {
        "task".into()
    }
    fn kind(&self) -> WorkspaceLeaseKind {
        WorkspaceLeaseKind::TempCopy
    }
    fn source_root(&self) -> String {
        String::new()
    }
    fn lease_root(&self) -> String {
        String::new()
    }
    fn path(&self) -> String {
        String::new()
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
        Err(AppError::new("unused"))
    }
    async fn release(&self) -> Result<(), AppError> {
        Ok(())
    }
}

fn context(leased: bool, per_node: bool) -> SupervisorContext {
    let mut context = SupervisorContext::default();
    if leased {
        context.envelope.workspace_lease = Some(Rc::new(Lease));
    }
    if per_node {
        context.envelope.node_workspaces = Some(NodeWorkspaces::PerNode);
    }
    context
}

#[test]
fn a_shared_task_lease_serializes_the_wave() {
    assert_eq!(node_parallelism(&context(true, false), 6.0), 1.0);
}

#[test]
fn per_node_workspaces_restore_the_configured_width_under_a_task_lease() {
    assert_eq!(node_parallelism(&context(true, true), 6.0), 6.0);
}

#[test]
fn no_lease_was_never_clamped_nodes_take_their_own_leases_downstream() {
    assert_eq!(node_parallelism(&context(false, false), 4.0), 4.0);
    assert_eq!(node_parallelism(&context(false, true), 4.0), 4.0);
}
