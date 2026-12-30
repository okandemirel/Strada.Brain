//! `campaign/campaign-status.ts`: the measured state of the build, for the channels. Every number
//! is copied from state the campaign already persisted or the task manager holds; a field nobody
//! measured stays absent and reads as "not measured".

mod format;
mod snapshot;
mod to_value;

pub use format::{
    format_campaign_status, format_duration, format_guardian_status, format_measurement,
};
pub use snapshot::{
    BuildCampaignStatusOptions, CampaignStatusSnapshot, ClaimSummary, MilestoneStatusSnapshot,
    ParkedSummary, RequirementSummary, ScopeGateWiring, TaskStatusSnapshot, build_campaign_status,
    describe_build, is_revivable, read_scenarios, snapshot_task, summarize_claims,
};
