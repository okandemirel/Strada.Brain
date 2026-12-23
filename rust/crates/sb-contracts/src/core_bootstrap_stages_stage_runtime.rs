//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub struct PlayerRunSpec {
    pub sessions: Option<String>,
    pub unfit: Option<String>,
    pub trimmed: Option<String>,
    pub max_actions: Option<f64>,
    pub deadline_seconds: Option<f64>,
    pub boot_deadline_seconds: Option<f64>,
    pub outcome_required: Option<bool>,
}
