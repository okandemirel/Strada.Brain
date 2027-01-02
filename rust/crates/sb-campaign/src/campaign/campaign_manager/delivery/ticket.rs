//! `transition::underTicket` and `ledger`: the tickets this campaign issues for its producers.

use crate::campaign::campaign_manager::transition::held;
use std::future::Future;
use std::rc::Rc;

use sb_acceptance::campaign::evidence_ledger::{EvidenceLedger, Settled};
use sb_acceptance::campaign::producer_evidence::{
    AskedMedium, EvidenceBinding, EvidenceDecision, EvidenceKind, EvidenceMedium, EvidenceTicket,
    ExecutionObservation, ReceiveOptions, RequestedSessions, issue_run_id, receive_evidence,
};
use sb_acceptance::campaign::producer_failure::receipt_of_failure;
use sb_js::JsString;
use sb_js::json::Value;
use sb_js::path::join;
use sb_rt::date_now;

use super::super::manager::PlayerFailure;
use super::super::manager::warn;
use super::super::{CampaignCell, CampaignManager};
use super::cam4::RepoState;
use crate::Error;

/// What a dispatch is asked for, as the caller fixes it.
#[derive(Clone, Debug)]
pub(crate) struct TicketBinding {
    pub kind: EvidenceKind,
    pub medium: AskedMedium,
    pub target: Option<String>,
    /// The artifact this run is about; its digest is measured before and after.
    pub artifact_path: Option<JsString>,
    pub process_owned: Option<bool>,
    /// The run itself writes into the artifact's folder: bind the digest taken before it.
    pub artifact_built_in_place: bool,
    /// Which of those media own a process whose exit must be measured.
    pub owns_process: Option<Vec<EvidenceMedium>>,
    pub requested_sessions: Option<RequestedSessions>,
}

impl TicketBinding {
    pub(crate) fn new(kind: EvidenceKind, medium: AskedMedium) -> Self {
        Self {
            kind,
            medium,
            target: None,
            artifact_path: None,
            process_owned: None,
            artifact_built_in_place: false,
            owns_process: None,
            requested_sessions: None,
        }
    }
}

/// What a run threw, with the receipt the failure carried (`ProducerFailure`).
#[derive(Clone, Debug)]
pub(crate) struct TicketFailure {
    pub error: Error,
    pub receipt: Option<JsString>,
}

impl From<Error> for TicketFailure {
    fn from(error: Error) -> Self {
        Self {
            error,
            receipt: None,
        }
    }
}

impl From<sb_contracts::AppError> for TicketFailure {
    fn from(error: sb_contracts::AppError) -> Self {
        Error::from(error).into()
    }
}

impl From<PlayerFailure> for TicketFailure {
    fn from(failure: PlayerFailure) -> Self {
        Self {
            error: failure.error.into(),
            receipt: failure.receipt,
        }
    }
}

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    static RUN_IDS: std::cell::RefCell<Option<Box<dyn FnMut() -> String>>> =
        const { std::cell::RefCell::new(None) };
}

/// Pin the run ids, as a recording pins `randomUUID`.
#[cfg(any(test, feature = "test-hooks"))]
pub fn set_run_ids(ids: Option<Box<dyn FnMut() -> String>>) {
    RUN_IDS.with(|r| *r.borrow_mut() = ids);
}

/// `crypto.randomUUID()`.
fn random_uuid() -> Result<String, Error> {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(id) = RUN_IDS.with(|r| r.borrow_mut().as_mut().map(|next| next())) {
        return Ok(id);
    }
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| Error::new(e.to_string()))?;
    Ok(sb_js::uuid_v4(bytes))
}

fn run_id() -> Result<String, Error> {
    let id = random_uuid()?;
    Ok(issue_run_id(move || id))
}

impl CampaignManager {
    /// The tickets this campaign issued, opened on first use; `None` once opening failed.
    pub(crate) fn ledger(&self) -> Option<Rc<EvidenceLedger>> {
        if let Some(opened) = self.evidence_ledger.borrow().as_ref() {
            return opened.clone();
        }
        let path = join(&[&self.project_root, ".strada", "campaign-evidence.db"]);
        let opened = match EvidenceLedger::new(&self.db, &path) {
            Ok(ledger) => Some(Rc::new(ledger)),
            Err(error) => {
                warn(
                    "The evidence ledger could not be opened — receipts will not be recorded",
                    [("error", error.to_string().into())],
                );
                None
            }
        };
        *self.evidence_ledger.borrow_mut() = Some(opened.clone());
        opened
    }

    /// Dispatch a producer under a TICKET: what was asked for is written before the work
    /// starts, and what came back is judged and written after. `run` answers the value and
    /// the producer's receipt.
    pub(crate) async fn under_ticket<T, F, Fut, D>(
        &self,
        campaign: Option<&CampaignCell>,
        milestone_id: Option<&str>,
        binding: TicketBinding,
        run: F,
        on_decision: D,
    ) -> Result<T, Error>
    where
        F: FnOnce(String) -> Fut,
        Fut: Future<Output = Result<(T, Option<JsString>), TicketFailure>>,
        D: FnOnce(&EvidenceDecision),
    {
        let Some(campaign) = campaign else {
            return match run(run_id()?).await {
                Ok((value, _)) => Ok(value),
                Err(failure) => Err(failure.error),
            };
        };
        // THE LEDGER IS THE EVIDENCE: a proof nobody could record is not a proof.
        let Some(ledger) = self.ledger() else {
            return Err(Error::new(
                "the evidence ledger could not be opened, so this producer's answer cannot be admitted",
            ));
        };
        // A PROJECT WITH NO REPOSITORY HAS NO DIRT.
        let repo_before = self.call_project_repo_state_async().await?;
        let dirty_before = if repo_before == RepoState::None {
            false
        } else {
            self.call_project_is_dirty_async().await?
        };
        let revision_before = self.call_project_revision_async().await?;
        let artifact_before = self
            .call_digest_artifact(binding.artifact_path.as_ref())
            .await?;
        let issued_at = date_now();
        let (campaign_id, generation, attempts, attempt_started) = campaign.with(|c| {
            let milestone = milestone_id.and_then(|id| held(c, id));
            (
                c.id.clone(),
                c.stop_generation.unwrap_or(0.0),
                milestone.map_or(0.0, |m| m.budgets.attempts),
                milestone
                    .and_then(|m| m.evidence.attempt_started_at_ms)
                    .unwrap_or(0.0),
            )
        });
        let milestone = milestone_id.unwrap_or("campaign").to_owned();
        let ticket = EvidenceTicket {
            issued_at,
            requested_sessions: binding.requested_sessions.clone(),
            binding: EvidenceBinding {
                campaign_id,
                generation,
                attempt_id: format!(
                    "{milestone}-{}-{}",
                    sb_js::number::number_to_string(attempts),
                    sb_js::number::number_to_string(attempt_started)
                ),
                milestone_id: milestone,
                run_id: run_id()?,
                kind: binding.kind,
                medium: binding.medium.clone(),
                revision: revision_before,
                dirty: dirty_before,
                target: binding.target.clone(),
                artifact_sha256: artifact_before.clone(),
                process_owned: binding.process_owned,
                owns_process: binding.owns_process.clone(),
            },
        };
        ledger.issue(&ticket).map_err(|e| {
            Error::new(format!(
                "the evidence ledger could not record the ticket ({e}), so this producer's answer cannot be admitted"
            ))
        })?;
        let ran = run(ticket.binding.run_id.clone()).await;
        // THE RECEIPT A FAILURE CARRIED: the failure still propagates, its evidence is kept.
        let (completed, receipt) = match &ran {
            Ok((_, receipt)) => (true, receipt.clone()),
            Err(failure) => {
                let carried = failure.receipt.clone().map(Value::from);
                (false, receipt_of_failure(carried.as_ref()))
            }
        };
        let repo_now = self.call_project_repo_state_async().await?;
        let revision_now = self.call_project_revision_async().await?;
        let dirty_now = if repo_now == RepoState::None {
            false
        } else {
            self.call_project_is_dirty_async().await?
        };
        let artifact_now = if binding.artifact_built_in_place {
            artifact_before
        } else {
            self.call_digest_artifact(binding.artifact_path.as_ref())
                .await?
        };
        // THE TICKET AS IT WAS ISSUED, and only what this caller observed.
        let decision = receive_evidence(
            Some(&ticket),
            receipt.as_ref(),
            &ExecutionObservation {
                completed,
                exit_code: None,
                timed_out: false,
            },
            &ReceiveOptions {
                revision_now: Some(revision_now),
                dirty_now: Some(dirty_now),
                source_unknown: (repo_now == RepoState::Unknown).then_some(true),
                artifact_sha256: binding
                    .artifact_path
                    .as_ref()
                    .map(|_| artifact_now.unwrap_or_default()),
            },
        );
        on_decision(&decision);
        // A SETTLEMENT THAT DID NOT SETTLE comes back as a value.
        let unsettled = match ledger.settle(&ticket.binding.run_id, receipt.as_ref(), &decision) {
            Ok(Settled::Recorded | Settled::Unchanged) => None,
            Ok(other) => Some(other.as_str().to_owned()),
            Err(error) => Some(error.to_string()),
        };
        if let Some(error) = unsettled {
            warn(
                "A producer receipt could not be recorded",
                [("error", error.as_str().into())],
            );
            // …and a run that already failed keeps its own cause.
            if completed {
                return Err(Error::new(format!(
                    "the evidence ledger could not record the receipt ({error}), so this producer's answer cannot be admitted"
                )));
            }
        }
        match ran {
            Ok((value, _)) => Ok(value),
            Err(failure) => Err(failure.error),
        }
    }
}
