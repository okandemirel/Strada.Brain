//! `supervisor/supervisor-brain.ts`: the pipeline from a task to its aggregated result
//! (decompose, match capabilities, assign providers, dispatch, verify, aggregate).

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::goals::types::GoalTree;
use sb_goals::goals::decompose::decomposer::{DecomposeOptions, GoalDecomposer};
use sb_goals::goals::goal_storage::{GoalStorage, NodeUpdate};
use sb_js::JsString;
use sb_rt::{Task, start};

pub mod dag;
pub mod pipeline;
pub mod policy;
pub mod resume;
pub mod telemetry;
pub mod verification;

pub use dag::{dependent_closure, effective_leaf_dependencies, invalidation_targets};
#[cfg(any(test, feature = "test-hooks"))]
pub use pipeline::test_edges;
pub use pipeline::{ExecuteNodeFn, SupervisorBrain, SupervisorBrainOptions};
pub use policy::node_parallelism;
pub use resume::{completed_plan_on_resume, stop_after_deadline};
pub use verification::{VERIFY_TIMEOUT_MS, with_verify_deadline};

/// What the brain needs of the goal decomposer.
pub trait SupervisorDecomposer {
    fn should_decompose(&self, prompt: &JsString) -> bool;

    /// The promise `decomposeProactive` returns.
    fn decompose_proactive(
        self: Rc<Self>,
        session_id: String,
        task: JsString,
        options: DecomposeOptions,
    ) -> Task<Result<GoalTree, AppError>>;
}

impl SupervisorDecomposer for GoalDecomposer {
    fn should_decompose(&self, prompt: &JsString) -> bool {
        GoalDecomposer::should_decompose(self, prompt)
    }

    fn decompose_proactive(
        self: Rc<Self>,
        session_id: String,
        task: JsString,
        options: DecomposeOptions,
    ) -> Task<Result<GoalTree, AppError>> {
        start(async move {
            GoalDecomposer::decompose_proactive(self, session_id, task, options)
                .await
                .map_err(|error| AppError::new(error.to_string()))
        })
    }
}

/// Where a node's status lives.
pub trait NodeStatusStore {
    fn update_node_status(
        &self,
        node_id: &str,
        status: &str,
        update: NodeUpdate,
    ) -> Result<(), AppError>;
}

impl NodeStatusStore for GoalStorage {
    fn update_node_status(
        &self,
        node_id: &str,
        status: &str,
        update: NodeUpdate,
    ) -> Result<(), AppError> {
        GoalStorage::update_node_status(self, node_id, status, update)
            .map_err(|error| AppError::new(error.to_string()))
    }
}
