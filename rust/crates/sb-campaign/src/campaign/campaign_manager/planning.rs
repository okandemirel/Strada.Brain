//! What the campaign asks of the planner.

use sb_acceptance::campaign::types::PlannedLadder;
use sb_config::config::scope_gate_mode::ScopeGateMode;
use sb_js::JsString;

use crate::Error;
use crate::campaign::campaign_planner::{
    CampaignPlanner, CoverageGaps, CoverageIdentityOptions, CoverageMilestone,
    CoverageResolutionOptions,
};

/// The calls of `CampaignPlanner` the campaign makes.
#[async_trait::async_trait(?Send)]
pub trait CampaignPlanning {
    async fn plan_milestones(
        &self,
        gdd_text: &JsString,
        gdd_path: Option<&JsString>,
        style_note: Option<&JsString>,
        scope_gate: Option<ScopeGateMode>,
    ) -> Result<PlannedLadder, Error>;
    /// `typeof planner.complete === "function"`.
    fn has_complete(&self) -> bool {
        true
    }
    async fn complete(&self, system: &str, user: &JsString) -> Result<JsString, Error>;
    async fn resolve_coverage_gaps(
        &self,
        gdd_text: &JsString,
        requirements: &[JsString],
        milestones: &[CoverageMilestone],
        options: Option<&CoverageResolutionOptions>,
    ) -> Result<CoverageGaps, Error>;
    async fn audit_coverage(
        &self,
        gdd_text: &JsString,
        milestones: &[CoverageMilestone],
        options: &CoverageIdentityOptions,
    ) -> Result<Vec<JsString>, Error>;
}

#[async_trait::async_trait(?Send)]
impl CampaignPlanning for CampaignPlanner {
    async fn plan_milestones(
        &self,
        gdd_text: &JsString,
        gdd_path: Option<&JsString>,
        style_note: Option<&JsString>,
        scope_gate: Option<ScopeGateMode>,
    ) -> Result<PlannedLadder, Error> {
        CampaignPlanner::plan_milestones(self, gdd_text, gdd_path, style_note, scope_gate).await
    }

    async fn complete(&self, system: &str, user: &JsString) -> Result<JsString, Error> {
        CampaignPlanner::complete(self, system, user).await
    }

    async fn resolve_coverage_gaps(
        &self,
        gdd_text: &JsString,
        requirements: &[JsString],
        milestones: &[CoverageMilestone],
        options: Option<&CoverageResolutionOptions>,
    ) -> Result<CoverageGaps, Error> {
        CampaignPlanner::resolve_coverage_gaps(self, gdd_text, requirements, milestones, options)
            .await
    }

    async fn audit_coverage(
        &self,
        gdd_text: &JsString,
        milestones: &[CoverageMilestone],
        options: &CoverageIdentityOptions,
    ) -> Result<Vec<JsString>, Error> {
        CampaignPlanner::audit_coverage(self, gdd_text, milestones, options).await
    }
}
