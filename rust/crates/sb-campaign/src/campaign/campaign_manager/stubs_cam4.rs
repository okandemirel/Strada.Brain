//! Called from part 1, ported by W9-CAM4, which replaces this file.

use sb_acceptance::campaign::requirement_ledger::LedgerReadOptions;

use super::{CampaignCell, CampaignManager};
use crate::Error;

/// What `ensureLedger` and `ensureLedgerRead` answer.
#[derive(Clone, Debug, Default)]
pub struct LedgerOutcome {
    pub changed: bool,
    pub note: Option<sb_js::JsString>,
}

impl CampaignManager {
    pub(crate) fn project_revision(&self) -> Result<String, Error> {
        panic!("W9-CAM4: projectRevision is not ported yet")
    }

    pub(crate) async fn ensure_ledger(
        &self,
        _campaign: &CampaignCell,
    ) -> Result<LedgerOutcome, Error> {
        panic!("W9-CAM4: ensureLedger is not ported yet")
    }

    pub(crate) fn ensure_ledger_read(
        &self,
        _campaign: &CampaignCell,
    ) -> Result<LedgerOutcome, Error> {
        panic!("W9-CAM4: ensureLedgerRead is not ported yet")
    }

    pub(crate) async fn complete_ledger_pass_after_submit(
        &self,
        _campaign_id: &str,
    ) -> Result<(), Error> {
        panic!("W9-CAM4: completeLedgerPassAfterSubmit is not ported yet")
    }

    pub(crate) fn ledger_options(
        &self,
        _campaign: &CampaignCell,
    ) -> Result<LedgerReadOptions, Error> {
        panic!("W9-CAM4: ledgerOptions is not ported yet")
    }
}
