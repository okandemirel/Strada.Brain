//! The calls this part makes into part 3 of the class (W9-CAM4), one `call_` each, and the
//! stubs those methods are until that part lands. With `test-hooks` a test may stand in for
//! them; a product build has the direct call only.

use sb_acceptance::campaign::model::{Campaign, CampaignMilestone};
use sb_acceptance::campaign::producer_evidence::EvidenceDecision;
use sb_acceptance::campaign::requirement_ledger::LedgerAmendment;
use sb_js::JsString;

use super::super::{CampaignCell, CampaignManager};
use crate::Error;

/// `"revision" | "none" | "unknown"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepoState {
    Revision,
    None,
    Unknown,
}

/// What `readLedger` answers that this part reads.
#[derive(Clone, Debug, Default)]
pub struct LedgerRead {
    pub amendment: Option<LedgerAmendment>,
}

/// The methods of part 3, as a test stands in for them.
#[cfg(any(test, feature = "test-hooks"))]
#[async_trait::async_trait(?Send)]
pub trait Cam4Parts {
    fn project_is_dirty(&self) -> Result<bool, Error>;
    fn project_repo_state(&self) -> Result<RepoState, Error>;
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

/// The stubs W9-CAM4 replaces.
impl CampaignManager {
    pub(crate) fn project_is_dirty(&self) -> Result<bool, Error> {
        panic!("W9-CAM4: projectIsDirty is not ported yet")
    }

    pub(crate) fn project_repo_state(&self) -> Result<RepoState, Error> {
        panic!("W9-CAM4: projectRepoState is not ported yet")
    }

    pub(crate) fn project_fingerprint(&self) -> Result<String, Error> {
        panic!("W9-CAM4: projectFingerprint is not ported yet")
    }

    pub(crate) async fn project_revision_async(&self) -> Result<String, Error> {
        panic!("W9-CAM4: projectRevisionAsync is not ported yet")
    }

    pub(crate) async fn project_is_dirty_async(&self) -> Result<bool, Error> {
        panic!("W9-CAM4: projectIsDirtyAsync is not ported yet")
    }

    pub(crate) async fn project_repo_state_async(&self) -> Result<RepoState, Error> {
        panic!("W9-CAM4: projectRepoStateAsync is not ported yet")
    }

    pub(crate) async fn digest_artifact(
        &self,
        _path: Option<&JsString>,
    ) -> Result<Option<String>, Error> {
        panic!("W9-CAM4: digestArtifact is not ported yet")
    }

    pub(crate) fn sprint_start_ms(&self, _milestone: &CampaignMilestone) -> Result<f64, Error> {
        panic!("W9-CAM4: sprintStartMs is not ported yet")
    }

    pub(crate) fn verified_sessions_for(
        &self,
        _campaign: &Campaign,
        _artifact_path: Option<&JsString>,
    ) -> Result<Vec<f64>, Error> {
        panic!("W9-CAM4: verifiedSessionsFor is not ported yet")
    }

    pub(crate) fn sessions_one_run_asks_for(&self, _campaign: &Campaign) -> Result<f64, Error> {
        panic!("W9-CAM4: sessionsOneRunAsksFor is not ported yet")
    }

    pub(crate) fn refused_proof(
        &self,
        _decision: Option<&EvidenceDecision>,
        _what: &str,
    ) -> Option<JsString> {
        panic!("W9-CAM4: refusedProof is not ported yet")
    }

    pub(crate) fn awaiting_prompt_note(
        &self,
        _campaign: &CampaignCell,
    ) -> Result<Option<JsString>, Error> {
        panic!("W9-CAM4: awaitingPromptNote is not ported yet")
    }

    pub(crate) fn read_ledger(&self, _campaign: &CampaignCell) -> Result<LedgerRead, Error> {
        panic!("W9-CAM4: readLedger is not ported yet")
    }
}

impl CampaignManager {
    pub(crate) fn call_project_is_dirty(&self) -> Result<bool, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = stand_in() {
            return parts.project_is_dirty();
        }
        self.project_is_dirty()
    }

    pub(crate) fn call_project_repo_state(&self) -> Result<RepoState, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = stand_in() {
            return parts.project_repo_state();
        }
        self.project_repo_state()
    }

    pub(crate) fn call_project_fingerprint(&self) -> Result<String, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = stand_in() {
            return parts.project_fingerprint();
        }
        self.project_fingerprint()
    }

    pub(crate) async fn call_project_revision_async(&self) -> Result<String, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = stand_in() {
            return parts.project_revision_async().await;
        }
        self.project_revision_async().await
    }

    pub(crate) async fn call_project_is_dirty_async(&self) -> Result<bool, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = stand_in() {
            return parts.project_is_dirty_async().await;
        }
        self.project_is_dirty_async().await
    }

    pub(crate) async fn call_project_repo_state_async(&self) -> Result<RepoState, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = stand_in() {
            return parts.project_repo_state_async().await;
        }
        self.project_repo_state_async().await
    }

    pub(crate) async fn call_digest_artifact(
        &self,
        path: Option<&JsString>,
    ) -> Result<Option<String>, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = stand_in() {
            return parts.digest_artifact(path).await;
        }
        self.digest_artifact(path).await
    }

    pub(crate) fn call_sprint_start_ms(&self, milestone: &CampaignMilestone) -> Result<f64, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = stand_in() {
            return parts.sprint_start_ms(milestone);
        }
        self.sprint_start_ms(milestone)
    }

    pub(crate) fn call_verified_sessions_for(
        &self,
        campaign: &Campaign,
        artifact_path: Option<&JsString>,
    ) -> Result<Vec<f64>, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = stand_in() {
            return parts.verified_sessions_for(campaign, artifact_path);
        }
        self.verified_sessions_for(campaign, artifact_path)
    }

    pub(crate) fn call_sessions_one_run_asks_for(&self, campaign: &Campaign) -> Result<f64, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = stand_in() {
            return parts.sessions_one_run_asks_for(campaign);
        }
        self.sessions_one_run_asks_for(campaign)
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
        self.awaiting_prompt_note(campaign)
    }

    pub(crate) fn call_read_ledger(&self, campaign: &CampaignCell) -> Result<LedgerRead, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = stand_in() {
            return parts.read_ledger(campaign);
        }
        self.read_ledger(campaign)
    }
}
