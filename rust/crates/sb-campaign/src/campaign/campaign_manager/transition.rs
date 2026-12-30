//! Task ownership, carried-out stops and the one synchronous save.

use sb_acceptance::campaign::model::CampaignMilestone;

use super::{CampaignCell, CampaignManager};
use crate::Error;

impl CampaignManager {
    pub(crate) fn adopt_task(&self, _campaign: &CampaignCell, _task_id: &str) -> Result<(), Error> {
        panic!("W9-CAM2: adoptTask is not ported yet")
    }

    pub(crate) async fn land_recorded_stop(&self, _campaign: &CampaignCell) -> Result<(), Error> {
        panic!("W9-CAM2: landRecordedStop is not ported yet")
    }

    pub(crate) fn generation_is_current(&self, _campaign: &CampaignCell) -> Result<bool, Error> {
        panic!("W9-CAM2: generationIsCurrent is not ported yet")
    }

    /// `false`: the save was refused. `ledger_cleared` is a copy dropping its ledger on purpose.
    pub(crate) fn persist(
        &self,
        _campaign: &CampaignCell,
        _ledger_cleared: bool,
    ) -> Result<bool, Error> {
        panic!("W9-CAM2: persist is not ported yet")
    }
}

pub fn remember_owned_task(_milestone: &mut CampaignMilestone, _task_id: &str) {
    panic!("W9-CAM2: rememberOwnedTask is not ported yet")
}
