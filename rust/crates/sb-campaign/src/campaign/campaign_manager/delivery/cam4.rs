//! The calls this part makes into part 3 of the class, one `call_` each. With `test-hooks` a
//! test may stand in for them; a product build has the direct call only.

#[cfg(any(test, feature = "test-hooks"))]
use sb_acceptance::campaign::model::Campaign;
use sb_acceptance::campaign::model::CampaignMilestone;
use sb_acceptance::campaign::producer_evidence::EvidenceDecision;
use sb_acceptance::campaign::requirement_ledger::LedgerAmendment;
use sb_js::JsString;

pub use super::super::repo::RepoState;
use super::super::{CampaignCell, CampaignManager};
use crate::Error;

/// What `readLedger` answers that this part reads.
#[derive(Clone, Debug, Default)]
pub struct LedgerRead {
    pub amendment: Option<LedgerAmendment>,
}

/// The methods of part 3, as a test stands in for them.
#[cfg(any(test, feature = "test-hooks"))]
#[async_trait::async_trait(?Send)]
pub trait Cam4Parts {
    fn project_fingerprint(&self) -> Result<String, Error>;
    async fn project_revision_async(&self) -> Result<String, Error>;
    async fn project_is_dirty_async(&self) -> Result<bool, Error>;
    async fn project_repo_state_async(&self) -> Result<RepoState, Error>;
    async fn digest_artifact(&self, path: Option<&JsString>) -> Result<Option<String>, Error>;
    fn sprint_start_ms(&self, milestone: &CampaignMilestone) -> Result<f64, Error>;
    fn verified_sessions_for(
        &self,
        campaign: &Campaign,
        artifact_path: Option<&JsString>,
    ) -> Result<Vec<f64>, Error>;
    fn sessions_one_run_asks_for(&self, campaign: &Campaign) -> Result<f64, Error>;
    fn refused_proof(&self, decision: Option<&EvidenceDecision>, what: &str) -> Option<JsString>;
    fn awaiting_prompt_note(&self, campaign: &CampaignCell) -> Result<Option<JsString>, Error>;
    fn read_ledger(&self, campaign: &CampaignCell) -> Result<LedgerRead, Error>;
}

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    static STAND_IN: std::cell::RefCell<Option<std::rc::Rc<dyn Cam4Parts>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(any(test, feature = "test-hooks"))]
pub fn set_cam4_parts(parts: Option<std::rc::Rc<dyn Cam4Parts>>) {
    STAND_IN.with(|s| *s.borrow_mut() = parts);
}

#[cfg(any(test, feature = "test-hooks"))]
fn stand_in() -> Option<std::rc::Rc<dyn Cam4Parts>> {
    STAND_IN.with(|s| s.borrow().clone())
}

impl CampaignManager {
    pub(crate) fn call_project_fingerprint(&self) -> Result<String, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = stand_in() {
            return parts.project_fingerprint();
        }
        Ok(self.project_fingerprint())
    }

    pub(crate) async fn call_project_revision_async(&self) -> Result<String, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = stand_in() {
            return parts.project_revision_async().await;
        }
        Ok(self.project_revision_async().await)
    }

    pub(crate) async fn call_project_is_dirty_async(&self) -> Result<bool, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = stand_in() {
            return parts.project_is_dirty_async().await;
        }
        Ok(self.project_is_dirty_async().await)
    }

    pub(crate) async fn call_project_repo_state_async(&self) -> Result<RepoState, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = stand_in() {
            return parts.project_repo_state_async().await;
        }
        Ok(self.project_repo_state_async().await)
    }

    pub(crate) async fn call_digest_artifact(
        &self,
        path: Option<&JsString>,
    ) -> Result<Option<String>, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = stand_in() {
            return parts.digest_artifact(path).await;
        }
        let path = path.map(JsString::to_string_lossy);
        Ok(self.digest_artifact(path).await)
    }

    pub(crate) fn call_sprint_start_ms(&self, milestone: &CampaignMilestone) -> Result<f64, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = stand_in() {
            return parts.sprint_start_ms(milestone);
        }
        Ok(self.sprint_start_ms(milestone))
    }

    pub(crate) fn call_verified_sessions_for(
        &self,
        campaign: &CampaignCell,
        artifact_path: Option<&JsString>,
    ) -> Result<Vec<f64>, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = stand_in() {
            return parts
                .verified_sessions_for(&campaign.with(|c| c.campaign.clone()), artifact_path);
        }
        let path = artifact_path.map(JsString::to_string_lossy);
        Ok(self.verified_sessions_for(Some(campaign), path.as_deref()))
    }

    pub(crate) fn call_sessions_one_run_asks_for(
        &self,
        campaign: &CampaignCell,
    ) -> Result<f64, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = stand_in() {
            return parts.sessions_one_run_asks_for(&campaign.with(|c| c.campaign.clone()));
        }
        self.sessions_one_run_asks_for(Some(campaign))
    }

    pub(crate) fn call_refused_proof(
        &self,
        decision: Option<&EvidenceDecision>,
        what: &str,
    ) -> Option<JsString> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = stand_in() {
            return parts.refused_proof(decision, what);
        }
        self.refused_proof(decision, what)
    }

    pub(crate) fn call_awaiting_prompt_note(
        &self,
        campaign: &CampaignCell,
    ) -> Result<Option<JsString>, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = stand_in() {
            return parts.awaiting_prompt_note(campaign);
        }
        Ok(self.awaiting_prompt_note(campaign))
    }

    pub(crate) fn call_read_ledger(&self, campaign: &CampaignCell) -> Result<LedgerRead, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = stand_in() {
            return parts.read_ledger(campaign);
        }
        let read = self.read_ledger(campaign)?;
        Ok(LedgerRead {
            amendment: read.amendment,
        })
    }
}
