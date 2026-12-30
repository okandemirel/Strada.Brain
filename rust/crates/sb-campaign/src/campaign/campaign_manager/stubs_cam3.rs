//! Called from part 1, ported by W9-CAM3, which replaces this file.

use sb_contracts::tasks::types::TaskStatus;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;

use super::{CampaignCell, CampaignManager};
use crate::Error;

impl CampaignManager {
    /// `submitCurrentMilestone(campaign, { countAttempt })`.
    pub(crate) fn submit_current_milestone(
        &self,
        _campaign: &CampaignCell,
        _count_attempt: Option<bool>,
    ) -> Result<(), Error> {
        panic!("W9-CAM3: submitCurrentMilestone is not ported yet")
    }

    pub(crate) fn enqueue_settle(
        &self,
        _campaign_id: &str,
        _work: Box<dyn FnOnce() -> LocalFuture<'static, Result<(), AppError>>>,
    ) {
        panic!("W9-CAM3: enqueueSettle is not ported yet")
    }

    pub(crate) async fn handle_task_settled(
        &self,
        _task_id: String,
        _status: TaskStatus,
        _output: JsString,
    ) -> Result<(), Error> {
        panic!("W9-CAM3: handleTaskSettled is not ported yet")
    }

    pub(crate) async fn on_draft_settled(
        &self,
        _campaign: &CampaignCell,
        _status: TaskStatus,
        _output: JsString,
    ) -> Result<(), Error> {
        panic!("W9-CAM3: onDraftSettled is not ported yet")
    }

    pub(crate) async fn on_milestone_outcome(
        &self,
        _campaign: &CampaignCell,
        _milestone_id: &str,
        _status: TaskStatus,
        _output: JsString,
        _count_attempt: bool,
    ) -> Result<(), Error> {
        panic!("W9-CAM3: onMilestoneOutcome is not ported yet")
    }
}
