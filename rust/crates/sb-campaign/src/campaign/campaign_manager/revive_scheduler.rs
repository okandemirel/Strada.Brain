//! Retiring lineages, self-revival, its timers and the resume after a restart.

use sb_contracts::tasks::types::TaskStatus;
use sb_js::JsString;

use super::{CampaignCell, CampaignManager};
use crate::Error;

/// How long before a self-revived implementation failure tries again.
pub const IMPLEMENTATION_REVIVE_DELAY_MS: f64 = 5.0 * 60_000.0;

impl CampaignManager {
    /// `recoverable` marks a retirement the campaign can come back from.
    pub(crate) fn cancel_live_lineages(
        &self,
        _campaign: &CampaignCell,
        _reason: &str,
        _recoverable: bool,
    ) -> Result<(), Error> {
        panic!("W9-CAM2: cancelLiveLineages is not ported yet")
    }

    pub(crate) async fn self_revive_implementation(
        &self,
        _campaign: &CampaignCell,
        _milestone_id: &str,
        _status: TaskStatus,
        _cause: &JsString,
    ) -> Result<bool, Error> {
        panic!("W9-CAM2: selfReviveImplementation is not ported yet")
    }

    /// The stable root of this task's lineage, or the task itself.
    pub(crate) fn lineage_root_of(&self, _task_id: &str) -> String {
        panic!("W9-CAM2: lineageRootOf is not ported yet")
    }

    pub(crate) fn lineage_was_cancelled_on_purpose(&self, _task_id: &str) -> bool {
        panic!("W9-CAM2: lineageWasCancelledOnPurpose is not ported yet")
    }

    pub(crate) fn outage_cause(&self, _detail: &JsString) -> JsString {
        panic!("W9-CAM2: outageCause is not ported yet")
    }

    pub(crate) fn resubmit_soon(&self, _campaign_id: &str) {
        panic!("W9-CAM2: resubmitSoon is not ported yet")
    }

    pub(crate) fn schedule_auto_revive(
        &self,
        _campaign_id: &str,
        _delay_ms: f64,
        _expected_at: Option<f64>,
    ) {
        panic!("W9-CAM2: scheduleAutoRevive is not ported yet")
    }
}
