//! `onMilestoneOutcome`: what a settled sprint's result does to its milestone. The stages of
//! a completed one follow in [`completion`](super::completion) and
//! [`final_gate`](super::final_gate), the unfinished one in [`failure`](super::failure).

use sb_acceptance::campaign::playmode_run::{PlaymodeRunEvidence, read_playmode_run};
use sb_acceptance::campaign::scope_settle::{
    WorkerRunRecord, ended_on_outage, prose_fails_only_on_acceptance,
    record_fails_only_on_acceptance,
};
use sb_acceptance::campaign::scope_types::ScopeGateMode;
use sb_contracts::tasks::types::TaskStatus;
use sb_js::JsString;
use sb_rt::{date_now, start};
use sb_verify::agents::autonomy::verifier_pipeline::is_terminal_failure_report;

use super::super::manager::warn;
use super::super::project_repo::attempt_run_id;
use super::super::transition::joined;
use super::super::{CampaignCell, CampaignManager};
use super::common::{head, milestone_of, set};
use crate::Error;
use crate::campaign::campaign_budget_wait::{BudgetHold, hold_for_budget};
use crate::re::{Rx, js_regex};

js_regex!(CAPTUR, r"captur", "i");

/// `String(value)` of a sentence that may be absent.
pub(super) fn shown(text: Option<&JsString>) -> JsString {
    text.cloned().unwrap_or_else(|| "undefined".into())
}

impl CampaignManager {
    pub(crate) async fn on_milestone_outcome(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        mut status: TaskStatus,
        mut output: JsString,
        count_attempt: bool,
    ) -> Result<(), Error> {
        if self.wait_for_budget(campaign, milestone_id, status, &output)? {
            self.persist(campaign, false)?;
            return Ok(());
        }
        // THE LEDGER BEFORE THE VERDICT. Off mode reads nothing.
        if self.scope_gate_mode != ScopeGateMode::Off {
            let ledger = self.call_ensure_ledger(campaign).await?;
            if ledger.changed {
                self.persist(campaign, false)?;
            }
            if let Some(note) = ledger.note.filter(|n| !n.is_empty()) {
                self.tell(campaign, note).await;
            }
        }
        // THE SCOPE GATE DECIDES only when it is on and the campaign holds a readable ledger.
        let scope_decides = self.scope_decides(campaign);
        if status == TaskStatus::Completed
            && let Err(error) = self.reject_red_runs(
                campaign,
                milestone_id,
                scope_decides,
                &mut status,
                &mut output,
            )
        {
            // Best-effort, but never SILENT.
            warn(
                "Could not read this sprint's test evidence — the other gates still apply",
                [
                    ("id", campaign.with(|c| c.id.clone()).into()),
                    ("milestone", milestone_id.into()),
                    ("error", error.message().into()),
                ],
            );
        }

        // HOW THE RUN ENDED, AS DATA.
        if status == TaskStatus::Completed && scope_decides {
            let integrity =
                milestone_of(campaign, milestone_id).and_then(|m| self.tip_integrity(&m));
            if ended_on_outage(integrity.as_ref().map(|i| &i.run)) {
                warn(
                    "Milestone run ended on a provider outage — taking the outage path",
                    [
                        ("id", campaign.with(|c| c.id.clone()).into()),
                        ("milestone", milestone_id.into()),
                    ],
                );
                status = TaskStatus::Failed;
            }
        } else if status == TaskStatus::Completed
            && is_terminal_failure_report(Some(&output), false)?
        {
            warn(
                "Milestone task completed with a terminal failure report — treating as failed",
                [
                    ("id", campaign.with(|c| c.id.clone()).into()),
                    ("milestone", milestone_id.into()),
                ],
            );
            status = TaskStatus::Failed;
        }

        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(());
        };
        // VISUAL EVIDENCE GATE, armed by the recorded planner demand; rows persisted before
        // that field fall back to a scan of the prompt.
        let visual_gate_armed = match milestone.spec.visual_gate_armed {
            Some(armed) => armed,
            None => CAPTUR.test(milestone.spec.prompt.units())?,
        };
        if status == TaskStatus::Completed && visual_gate_armed {
            let found = self.fresh_capture_evidence(&milestone)?;
            if !found && milestone.budgets.visual_evidence_bounced != Some(true) {
                set(
                    campaign,
                    milestone_id,
                    &["visualEvidenceBounced", "prompt"],
                    |m| {
                        m.budgets.visual_evidence_bounced = Some(true);
                        m.spec.prompt.push(&VISUAL_EVIDENCE_MISSING.into());
                    },
                );
                self.persist(campaign, false)?;
                warn(
                    "Milestone completion rejected: no fresh visual evidence",
                    [
                        ("id", campaign.with(|c| c.id.clone()).into()),
                        ("milestone", milestone_id.into()),
                    ],
                );
                return self.call_submit_current_milestone(campaign, Some(false));
            }
        }

        if status == TaskStatus::Completed {
            return self
                .settle_completed(
                    campaign,
                    milestone_id,
                    output,
                    scope_decides,
                    visual_gate_armed,
                )
                .await;
        }
        self.settle_unfinished(campaign, milestone_id, status, output, count_attempt)
            .await
    }

    /// `holdForBudget` of the sprint; true when the settle was a budget wait.
    fn wait_for_budget(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        status: TaskStatus,
        output: &JsString,
    ) -> Result<bool, Error> {
        let Some(mut milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(false);
        };
        let id = campaign.with(|c| c.id.clone());
        let task_id = milestone.evidence.task_id.clone();
        let before = milestone.budgets.budget_wait.clone();
        let mut resubmit = false;
        let held = hold_for_budget(
            BudgetHold {
                tasks: self.budget_tasks.clone(),
                task_id: task_id.as_deref(),
                milestone: Some(&mut milestone),
                status,
                output,
                recheck: &mut |wait_ms| {
                    self.schedule_reconcile(&id, milestone_id, status, output.clone(), wait_ms);
                },
                resubmit: &mut |_| resubmit = true,
            },
            date_now(),
        )?;
        if milestone.budgets.budget_wait != before {
            let wait = milestone.budgets.budget_wait.clone();
            set(campaign, milestone_id, &["budgetWait"], |m| {
                m.budgets.budget_wait = wait;
            });
        }
        if resubmit {
            self.call_submit_current_milestone(campaign, Some(false))?;
        }
        Ok(held)
    }

    /// A completion whose last test run was red is no completion: the verdict derived from
    /// what the test tools printed, then this attempt's own run record.
    fn reject_red_runs(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        scope_decides: bool,
        status: &mut TaskStatus,
        output: &mut JsString,
    ) -> Result<(), Error> {
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(());
        };
        let latest = match milestone
            .evidence
            .task_id
            .as_deref()
            .filter(|t| !t.is_empty())
        {
            Some(task_id) => self.task_manager.find_latest_lineage_task(task_id)?,
            None => None,
        };
        let verdict = latest.and_then(|t| t.verification);
        let red = verdict
            .as_ref()
            .is_some_and(|v| v.tests_green == Some(false));
        // A RUN RED ONLY ON THE SYSTEM'S OWN CHECKS is the scope gate's to judge.
        let record = if scope_decides && red {
            Some(WorkerRunRecord::from(&self.sprint_record(&milestone)))
        } else {
            None
        };
        let only_acceptance =
            scope_decides && prose_fails_only_on_acceptance(verdict.as_ref(), record.as_ref());
        if let Some(verdict) = verdict.as_ref().filter(|_| red && !only_acceptance) {
            warn(
                "Milestone completion rejected: last test run was red",
                [
                    ("id", campaign.with(|c| c.id.clone()).into()),
                    ("milestone", milestone_id.into()),
                    ("detail", verdict.detail.clone().into()),
                ],
            );
            *status = TaskStatus::Failed;
            let text = joined(&[
                "Tests were RED at completion: ".into(),
                verdict.detail.clone(),
                ". ".into(),
                std::mem::take(output),
            ]);
            *output = head(&text, 2000);
        }
        // The NUnit record outranks the prose here too.
        let run = self.sprint_record(&milestone);
        let run_only_acceptance =
            scope_decides && record_fails_only_on_acceptance(Some(&WorkerRunRecord::from(&run)));
        // THE READER'S OWN VERDICT, not one of the counters it printed.
        if *status == TaskStatus::Completed
            && run.found
            && run.green == Some(false)
            && !run_only_acceptance
        {
            let detail = shown(run.detail.as_ref());
            warn(
                "Milestone completion rejected: the NUnit run record is red",
                [
                    ("id", campaign.with(|c| c.id.clone()).into()),
                    ("milestone", milestone_id.into()),
                    ("detail", detail.clone().into()),
                ],
            );
            let names = run.failed_names.as_ref().filter(|n| !n.is_empty());
            // Without names the key is assigned what it holds: it only takes its place.
            let held = milestone.stored.0.as_deref();
            let names_kept =
                names.is_none() && held.is_some_and(|m| m.get("testFailures").is_some());
            let keys = [
                "testVerdict",
                "testVerdictUnfiltered",
                "testRunSource",
                "testFailures",
            ];
            let keys = &keys[..if names_kept { 3 } else { 4 }];
            set(campaign, milestone_id, keys, |m| {
                m.evidence.test_verdict = None;
                m.evidence.test_verdict_unfiltered = None;
                m.evidence.test_run_source = Some(TestRunSource::Nunit);
                if let Some(names) = names {
                    m.evidence.test_failures = Some(names.iter().take(5).cloned().collect());
                }
            });
            *status = TaskStatus::Failed;
            let text = joined(&[
                "Tests were RED at completion (NUnit record): ".into(),
                detail,
                ". ".into(),
                std::mem::take(output),
            ]);
            *output = head(&text, 2000);
        }
        Ok(())
    }

    /// The run record this attempt's tools left, as `readPlaymodeRun` reads it.
    pub(super) fn sprint_record(
        &self,
        milestone: &sb_acceptance::campaign::model::CampaignMilestone,
    ) -> PlaymodeRunEvidence {
        let run_id = attempt_run_id(milestone);
        read_playmode_run(
            &self.project_root,
            self.sprint_start_ms(milestone),
            Some(&run_id),
            date_now(),
        )
    }

    /// `await restoreCommittedAcceptance(…)`.
    pub(super) async fn restore_acceptance(&self, campaign_id: &str) -> Vec<String> {
        let stored = self.acceptance_sources_of(campaign_id);
        let (root, id) = (self.project_root.clone(), campaign_id.to_owned());
        start(async move {
            sb_acceptance::campaign::acceptance_checkout::restore_committed_acceptance(
                &root,
                &id,
                sb_acceptance::campaign::acceptance_checkout::StoredAcceptance {
                    sources: &stored.sources,
                    error: stored.error.as_deref(),
                },
            )
            .await
        })
        .await
    }
}

use sb_acceptance::campaign::model::TestRunSource;

const VISUAL_EVIDENCE_MISSING: &str = "\n\nVISUAL EVIDENCE MISSING: the previous attempt reported completion but produced no NEW \
captured frame (Recordings/ or Assets/Art/Prerendered) since this sprint began. A sprint \
whose game draws nothing is not done. Run unity_playmode_verify with capture:true (or the \
capture path your work uses), confirm frames render with actual content, and only then report completion.";
