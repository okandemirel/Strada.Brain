//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub struct GoalTree {
    pub root_id: String,
    pub session_id: String,
    pub task_description: String,
    pub nodes: Vec<(String, crate::goals_types::GoalNode)>,
    pub created_at: f64,
    pub plan_summary: Option<String>,
}

#[derive(Clone)]
pub struct GoalNode {
    pub id: String,
    pub parent_id: Option<String>,
    pub task: String,
    pub depends_on: Vec<String>,
    pub depth: f64,
    pub status: crate::goals_types::GoalStatus,
    pub result: Option<String>,
    pub error: Option<String>,
    pub created_at: f64,
    pub updated_at: f64,
    pub started_at: Option<f64>,
    pub completed_at: Option<f64>,
    pub retry_count: Option<f64>,
    pub redecomposition_count: Option<f64>,
    pub review_status: Option<crate::goals_types::ReviewStatus>,
    pub review_iterations: Option<f64>,
}

#[derive(Clone)]
pub enum GoalStatus {
    Completed,
    Failed,
    Skipped,
    Pending,
    Executing,
}

#[derive(Clone)]
pub enum ReviewStatus {
    None,
    SpecReview,
    QualityReview,
    ReviewPassed,
    ReviewStuck,
}
