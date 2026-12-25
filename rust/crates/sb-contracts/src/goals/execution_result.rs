//! `goals/execution-result.ts`: the outcome of running a goal tree.

use sb_js::JsString;

use crate::goals::types::{GoalNodeId, GoalTree};

#[derive(Clone, Debug, PartialEq)]
pub struct ExecutionNodeResult {
    pub node_id: GoalNodeId,
    pub task: JsString,
    pub result: Option<JsString>,
    pub error: Option<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExecutionResult {
    pub tree: GoalTree,
    pub results: Vec<ExecutionNodeResult>,
    pub total_duration_ms: f64,
    pub failure_count: f64,
    pub aborted: bool,
}
