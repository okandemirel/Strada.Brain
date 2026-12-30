//! What part 3 calls that W9-CAM5 ports: `gddTextOf`, `treeForClosure`, `changedOnlyProse`,
//! `underTicket`. Each panics until that unit is merged. With `test-hooks` a test stands in for
//! them and for `gatherIndependentReview`.

use sb_acceptance::campaign::model::CampaignMilestone;
use sb_acceptance::campaign::producer_evidence::{
    EvidenceDecision, EvidenceKind, EvidenceMedium, RequestedSessions,
};
use sb_acceptance::campaign::review_findings::ReviewGateOutcome;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;

use super::{CampaignCell, CampaignManager};
use crate::Error;

/// What `treeForClosure` answers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TreeForClosure {
    pub revision: String,
    pub dirty: bool,
    pub tracked: bool,
    pub unknown: bool,
    pub for_closure: String,
}

/// The `binding` of `underTicket`, as far as this part fills it.
#[derive(Clone, Debug)]
pub struct TicketBinding {
    pub kind: EvidenceKind,
    pub medium: EvidenceMedium,
    pub target: Option<JsString>,
    pub artifact_path: Option<JsString>,
    pub requested_sessions: Option<RequestedSessions>,
}

/// The `run` of `underTicket`: the value and the producer's receipt.
pub type TicketWork<T> =
    Box<dyn FnOnce(String) -> LocalFuture<'static, Result<(T, Option<JsString>), AppError>>>;

/// The `onDecision` of `underTicket`.
pub type DecisionSink = Box<dyn FnOnce(EvidenceDecision)>;

#[cfg(any(test, feature = "test-hooks"))]
#[async_trait::async_trait(?Send)]
pub trait Part3Others {
    fn gdd_text_of(&self, campaign: Option<&CampaignCell>) -> Result<Option<JsString>, Error>;
    async fn tree_for_closure(&self) -> TreeForClosure;
    fn changed_only_prose(&self, milestone: &CampaignMilestone) -> bool;
    /// The run id the ticket hands the producer, and what the receiver decides after the run.
    fn ticket(
        &self,
        milestone_id: Option<&str>,
        binding: &TicketBinding,
    ) -> (String, Option<EvidenceDecision>);
    async fn gather_independent_review(
        &self,
        campaign: &CampaignCell,
    ) -> Result<ReviewGateOutcome, Error>;
}

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    static STAND_IN: std::cell::RefCell<Option<std::rc::Rc<dyn Part3Others>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(any(test, feature = "test-hooks"))]
pub fn set_part3_others(others: Option<std::rc::Rc<dyn Part3Others>>) {
    STAND_IN.with(|s| *s.borrow_mut() = others);
}

#[cfg(any(test, feature = "test-hooks"))]
fn others() -> Option<std::rc::Rc<dyn Part3Others>> {
    STAND_IN.with(|s| s.borrow().clone())
}

impl CampaignManager {
    pub(crate) fn gdd_text_of(
        &self,
        campaign: Option<&CampaignCell>,
    ) -> Result<Option<JsString>, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(others) = others() {
            return others.gdd_text_of(campaign);
        }
        let _ = campaign;
        panic!("W9-CAM5: gddTextOf is not ported yet")
    }

    pub(crate) async fn tree_for_closure(&self) -> TreeForClosure {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(others) = others() {
            return others.tree_for_closure().await;
        }
        panic!("W9-CAM5: treeForClosure is not ported yet")
    }

    pub(crate) fn changed_only_prose(&self, milestone: &CampaignMilestone) -> bool {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(others) = others() {
            return others.changed_only_prose(milestone);
        }
        let _ = milestone;
        panic!("W9-CAM5: changedOnlyProse is not ported yet")
    }

    pub(crate) async fn under_ticket<T: 'static>(
        &self,
        campaign: Option<&CampaignCell>,
        milestone_id: Option<&str>,
        binding: TicketBinding,
        run: TicketWork<T>,
        on_decision: DecisionSink,
    ) -> Result<T, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(others) = others() {
            if campaign.is_none() {
                return Ok(run(String::new()).await?.0);
            }
            let (run_id, decision) = others.ticket(milestone_id, &binding);
            let done = run(run_id).await;
            if let Some(decision) = decision {
                on_decision(decision);
            }
            return Ok(done?.0);
        }
        let _ = (campaign, milestone_id, binding, run, on_decision);
        panic!("W9-CAM5: underTicket is not ported yet")
    }

    pub(crate) async fn review_outcome(
        &self,
        campaign: &CampaignCell,
    ) -> Result<ReviewGateOutcome, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(others) = others() {
            return others.gather_independent_review(campaign).await;
        }
        self.gather_independent_review(campaign).await
    }
}
