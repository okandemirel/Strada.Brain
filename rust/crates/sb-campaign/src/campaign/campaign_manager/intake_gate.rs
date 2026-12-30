//! The approval gate, a new campaign, the draft and the planning launch.

use super::{CampaignCell, CampaignManager};
use crate::Error;

impl CampaignManager {
    pub(crate) fn is_idea_mode_before_approval(&self, _campaign: &CampaignCell) -> bool {
        panic!("W9-CAM2: isIdeaModeBeforeApproval is not ported yet")
    }

    pub(crate) fn submit_draft(
        &self,
        _campaign: &CampaignCell,
        _revision_note: Option<&sb_js::JsString>,
    ) -> Result<(), Error> {
        panic!("W9-CAM2: submitDraft is not ported yet")
    }

    pub(crate) async fn land_draft_stop(&self, _campaign: &CampaignCell) -> Result<(), Error> {
        panic!("W9-CAM2: landDraftStop is not ported yet")
    }
}
