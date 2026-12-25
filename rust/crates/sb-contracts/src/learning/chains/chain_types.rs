//! The declarations of `learning/chains/chain-types.ts` this unit refers to; the rest of the
//! file belongs to a later unit.

use sb_js::JsString;
use sb_js::json::Object;

use crate::goals::goal_validator::DagNode;
use crate::str_union::str_union;

/// What undoes a step.
#[derive(Clone, Debug, PartialEq)]
pub struct CompensatingAction {
    pub tool_name: JsString,
    /// Compensation parameter to source output key; every value is a string.
    pub input_mappings: Object,
}

/// A single step of the chain DAG.
#[derive(Clone, Debug, PartialEq)]
pub struct ChainStepNode {
    pub step_id: JsString,
    pub tool_name: JsString,
    pub depends_on: Vec<JsString>,
    pub reversible: bool,
    pub compensating_action: Option<CompensatingAction>,
}

impl DagNode for ChainStepNode {
    fn dag_id(&self) -> &JsString {
        &self.step_id
    }

    fn depends_on(&self) -> &[JsString] {
        &self.depends_on
    }
}

str_union!(RollbackStepState {
    RolledBack = "rolledBack",
    RollbackFailed = "rollbackFailed",
});

/// How one step's rollback went.
#[derive(Clone, Debug, PartialEq)]
pub struct RollbackStepResult {
    pub step_id: JsString,
    pub tool: JsString,
    pub success: bool,
    pub duration_ms: f64,
    pub state: RollbackStepState,
}

str_union!(RollbackFinalState {
    FullyRolledBack = "fully_rolled_back",
    PartiallyRolledBack = "partially_rolled_back",
    RollbackFailed = "rollback_failed",
});

#[derive(Clone, Debug, PartialEq)]
pub struct RollbackReport {
    pub steps_completed: Vec<JsString>,
    pub steps_rolled_back: Vec<RollbackStepResult>,
    pub rollback_failures: Vec<JsString>,
    pub final_state: RollbackFinalState,
}
