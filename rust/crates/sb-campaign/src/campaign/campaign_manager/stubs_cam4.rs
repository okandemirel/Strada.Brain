//! What part 1 calls into W9-CAM4 by these names: what `ensureLedger` answers, and
//! `projectRevision`, which is the non-blocking probe (the blocking copy is not ported).

use super::CampaignManager;
use crate::Error;

/// What `ensureLedger` and `ensureLedgerRead` answer.
#[derive(Clone, Debug, Default)]
pub struct LedgerOutcome {
    pub changed: bool,
    pub note: Option<sb_js::JsString>,
}

impl CampaignManager {
    pub(crate) async fn project_revision(&self) -> Result<String, Error> {
        Ok(self.project_revision_async().await)
    }
}
