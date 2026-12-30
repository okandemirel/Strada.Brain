//! Called from part 1, ported by W9-CAM5, which replaces this file.

use sb_acceptance::campaign::review_findings::ReviewGateOutcome;
use sb_js::JsString;

use super::{CampaignCell, CampaignManager};
use crate::Error;

/// What `amendApprovedGdd` answers when it took the document on disk.
#[derive(Clone, Debug)]
pub struct Amended {
    pub hash: String,
    pub note: Option<JsString>,
}

/// What `readNamedGdd` answers.
#[derive(Clone, Debug)]
pub enum NamedGdd {
    Read {
        text: JsString,
        path: String,
        source: String,
    },
    Refusal(JsString),
}

impl CampaignManager {
    pub(crate) fn amend_approved_gdd(&self, _campaign_id: &str) -> Result<Option<Amended>, Error> {
        panic!("W9-CAM5: amendApprovedGdd is not ported yet")
    }

    pub(crate) async fn gather_independent_review(
        &self,
        _campaign: &CampaignCell,
    ) -> Result<ReviewGateOutcome, Error> {
        panic!("W9-CAM5: gatherIndependentReview is not ported yet")
    }

    pub(crate) fn build_delivery_report(
        &self,
        _campaign: &CampaignCell,
        _negative_controls: bool,
    ) -> Result<JsString, Error> {
        panic!("W9-CAM5: buildDeliveryReport is not ported yet")
    }

    pub(crate) fn find_newest_gdd_path(
        &self,
        _written_since: Option<f64>,
    ) -> Result<Option<String>, Error> {
        panic!("W9-CAM5: findNewestGddPath is not ported yet")
    }

    pub(crate) fn read_named_gdd(&self, _named: &str) -> Result<NamedGdd, Error> {
        panic!("W9-CAM5: readNamedGdd is not ported yet")
    }

    pub(crate) fn persist_supplied_gdd(
        &self,
        _gdd_text: &JsString,
        _source_name: &str,
        _held: Option<bool>,
    ) -> Result<Option<String>, Error> {
        panic!("W9-CAM5: persistSuppliedGdd is not ported yet")
    }

    pub(crate) fn record_campaign_history(&self, _campaign: &CampaignCell) -> Result<(), Error> {
        // A manager with no recorder writes no history.
        if self.project_history.borrow().is_none() {
            return Ok(());
        }
        panic!("W9-CAM5: recordCampaignHistory is not ported yet")
    }
}
