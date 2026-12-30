//! What part 3 calls in part 4 (`delivery`), one `call_` each. With `test-hooks` a test may
//! stand in for them.

use sb_acceptance::campaign::model::CampaignMilestone;
use sb_acceptance::campaign::producer_evidence::{
    AskedMedium, EvidenceDecision, EvidenceKind, EvidenceMedium, RequestedSessions,
};
use sb_acceptance::campaign::review_findings::ReviewGateOutcome;
use sb_contracts::LocalFuture;
use sb_js::JsString;

pub(crate) use super::delivery::TreeForClosure;
use super::delivery::ticket;
use super::{CampaignCell, CampaignManager};
use crate::Error;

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
pub type TicketWork<T> = Box<
    dyn FnOnce(
        String,
    ) -> LocalFuture<'static, Result<(T, Option<JsString>), ticket::TicketFailure>>,
>;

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
    pub(crate) fn call_gdd_text_of(
        &self,
        campaign: Option<&CampaignCell>,
    ) -> Result<Option<JsString>, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(others) = others() {
            return others.gdd_text_of(campaign);
        }
        let snapshot = campaign.map(|cell| cell.with(|c| c.campaign.clone()));
        Ok(self.gdd_text_of(snapshot.as_ref()))
    }

    pub(crate) async fn call_tree_for_closure(&self) -> Result<TreeForClosure, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(others) = others() {
            return Ok(others.tree_for_closure().await);
        }
        self.tree_for_closure().await
    }

    pub(crate) fn call_changed_only_prose(&self, milestone: &CampaignMilestone) -> bool {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(others) = others() {
            return others.changed_only_prose(milestone);
        }
        self.changed_only_prose(milestone)
    }

    pub(crate) async fn call_under_ticket<T: 'static>(
        &self,
        campaign: Option<&CampaignCell>,
        milestone_id: Option<&str>,
        binding: TicketBinding,
        run: TicketWork<T>,
        on_decision: DecisionSink,
    ) -> Result<T, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(others) = others() {
            let done = if campaign.is_none() {
                run(String::new()).await
            } else {
                let (run_id, decision) = others.ticket(milestone_id, &binding);
                let done = run(run_id).await;
                if let Some(decision) = decision {
                    on_decision(decision);
                }
                done
            };
            return done.map(|d| d.0).map_err(|failure| failure.error);
        }
        let mut asked = ticket::TicketBinding::new(binding.kind, AskedMedium::One(binding.medium));
        asked.target = binding.target.as_ref().map(JsString::to_string_lossy);
        asked.artifact_path = binding.artifact_path;
        asked.requested_sessions = binding.requested_sessions;
        self.under_ticket(campaign, milestone_id, asked, run, |decision| {
            on_decision(decision.clone())
        })
        .await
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
