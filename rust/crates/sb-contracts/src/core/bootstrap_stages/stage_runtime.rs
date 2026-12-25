//! `PlayerRunSpec` of `core/bootstrap-stages/stage-runtime.ts`.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerRunSpec {
    pub sessions: Option<String>,
    pub unfit: Option<String>,
    pub trimmed: Option<String>,
    pub max_actions: Option<f64>,
    pub deadline_seconds: Option<f64>,
    pub boot_deadline_seconds: Option<f64>,
    pub outcome_required: Option<bool>,
}
