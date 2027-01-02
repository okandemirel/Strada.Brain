//! A sprint that did not complete: the time box, the uncharged and charged retries, the
//! coverage sprints' own exits, and at last the self-revival or the stop.

use sb_acceptance::campaign::model::{CampaignState, MilestoneStatus};
use sb_acceptance::campaign::requirement_identity::requirement_texts;
use sb_acceptance::campaign::scope_settle::{MAX_SCOPE_RESUBMITS, ended_on_outage};
use sb_acceptance::campaign::scope_types::ScopeGateMode;
use sb_contracts::tasks::types::TaskStatus;
use sb_js::JsString;
use sb_js::number::number_to_string;
use sb_orchestrate::supervisor::required_evidence::REQUIRED_EVIDENCE_PREFIX;
use sb_providers::agents::providers::provider_outage::{
    all_providers_cooling_down_ms, ms_since_newest_provider_failure, provider_failures_since,
};
use sb_rt::date_now;
use sb_tasks::tasks::auto_resume::strip_retry_machinery;
use sb_values::tasks::interruption::system_interrupted;

use super::super::coverage::unscheduled_gaps;
use super::super::manager::{info, warn};
use super::super::retry_policy::with_repair_budget;
use super::super::revive_scheduler::is_outage_caused_settle;
use super::super::transition::joined;
use super::super::{CampaignCell, CampaignManager};
use super::classify::capability_gap_in;
use super::common::{head, milestone_of, set, tail};
use super::final_gate::join;
use super::verdict::next_gap_round;
use crate::Error;
use crate::re::{Rx, js_regex};
use crate::units::{self, js, sl};

js_regex!(
    PREVIOUS_ATTEMPT_TAIL,
    r"\n\nThe previous attempt ended (?:(?!\n\nThe previous attempt ended )[\s\S])*?(?:first unmet requirement\.|Fix the root cause, do not repeat it\.(?! —))",
    "g"
);

const DEVAM: &str = "kampanya devam";
const MAX_GAP_SPRINTS_PER_ROUND: usize = 4;

/// What the failure path learned of how the run ended.
struct Ending {
    status: TaskStatus,
    output: JsString,
    keyed_outage: bool,
}

impl CampaignManager {
    pub(super) async fn settle_unfinished(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        status: TaskStatus,
        output: JsString,
        count_attempt: bool,
    ) -> Result<(), Error> {
        // THE SYSTEM'S OWN INTERRUPTION, not the word.
        let shutdown = system_interrupted(Some(&output));
        if !shutdown {
            let cell = campaign.clone();
            if self.escalate_if_past_time_box(&cell, milestone_id).await? {
                return Ok(());
            }
        }
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(());
        };
        let can_retry = milestone.budgets.attempts < self.max_milestone_attempts;
        // An outage-caused settle is not the sprint's failure.
        let mut outage = self.outage_caused(
            &output,
            all_providers_cooling_down_ms(&self.health),
            milestone_id,
            campaign,
        )?;
        // HOW THE RUN ENDED, AS DATA (scope gate on).
        let keyed_outage = self.scope_gate_mode == ScopeGateMode::On
            && ended_on_outage(self.tip_integrity(&milestone).as_ref().map(|i| &i.run));
        if self.scope_gate_mode == ScopeGateMode::On && !outage && !shutdown {
            if keyed_outage {
                outage = true;
            } else if can_retry
                && self.ended_on_machinery(&milestone, &output)
                && milestone.budgets.scope_resubmits.unwrap_or(0.0) < MAX_SCOPE_RESUBMITS
            {
                // Spent only when the resubmit below follows.
                let next = milestone.budgets.scope_resubmits.unwrap_or(0.0) + 1.0;
                set(campaign, milestone_id, &["scopeResubmits"], |m| {
                    m.budgets.scope_resubmits = Some(next);
                });
                outage = true;
            }
        }
        let id = campaign.with(|c| c.id.clone());
        // A graceful shutdown is the OPERATOR stopping the process.
        if shutdown {
            info(
                "Milestone resubmitted after a process shutdown — no attempt charged",
                [
                    ("id", id.into()),
                    ("milestone", milestone_id.into()),
                    ("attempts", milestone.budgets.attempts.into()),
                ],
            );
            return self.call_submit_current_milestone(campaign, Some(false));
        }
        if can_retry && outage {
            info(
                "Milestone resubmitted without charging an attempt",
                [
                    ("id", id.into()),
                    ("milestone", milestone_id.into()),
                    ("cause", "provider-outage".into()),
                ],
            );
            return self.call_submit_current_milestone(campaign, Some(false));
        }
        if can_retry && status == TaskStatus::Blocked {
            let reminder = "\n\nREMINDER: this is an autonomous campaign sprint — do not ask the user questions; make the strong choice and continue.";
            let held = units::index_of(milestone.spec.prompt.units(), &units::units(reminder), 0)
                .is_some();
            if !held {
                set(campaign, milestone_id, &["prompt"], |m| {
                    m.spec.prompt.push(&reminder.into());
                });
            }
            return self.call_submit_current_milestone(campaign, Some(count_attempt));
        }
        if can_retry {
            return self.retry_with_cause(campaign, milestone_id, status, &output, count_attempt);
        }
        let ending = Ending {
            status,
            output,
            keyed_outage,
        };
        // A gap sprint that spent its attempts does not take the remaining ones with it.
        if self
            .move_to_next_gap(campaign, milestone_id, &ending)
            .await?
        {
            return Ok(());
        }
        self.stop_or_revive(campaign, milestone_id, ending).await
    }

    fn outage_caused(
        &self,
        output: &JsString,
        cooling_ms: f64,
        milestone_id: &str,
        campaign: &CampaignCell,
    ) -> Result<bool, Error> {
        let since = milestone_of(campaign, milestone_id)
            .and_then(|m| {
                m.evidence
                    .attempt_started_at_ms
                    .or(m.evidence.started_at_ms)
            })
            .unwrap_or(0.0);
        let ms_since = ms_since_newest_provider_failure(&self.health, None);
        is_outage_caused_settle(
            output,
            cooling_ms,
            ms_since,
            provider_failures_since(since) as f64,
        )
    }

    /// The failure tail is retry CONTEXT, not history: exactly one is kept.
    fn retry_with_cause(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        status: TaskStatus,
        output: &JsString,
        count_attempt: bool,
    ) -> Result<(), Error> {
        let cleaned = strip_retry_machinery(output);
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(());
        };
        let stripped = PREVIOUS_ATTEMPT_TAIL.sub(milestone.spec.prompt.units(), "")?;
        let cause = if cleaned.is_empty() {
            "no cause the executor could name".into()
        } else {
            cleaned
        };
        let prompt = joined(&[
            js(stripped),
            format!("\n\nThe previous attempt ended {}: ", status.as_str()).into(),
            head(&cause, 400),
            ". Fix the root cause, do not repeat it — and do NOT spend this attempt auditing prior attempts: continue the sprint's actual work from the first unmet requirement.".into(),
        ]);
        set(campaign, milestone_id, &["prompt"], |m| {
            m.spec.prompt = prompt
        });
        // The art directive is not only for completions.
        let snapshot = campaign.with(|c| c.campaign.clone());
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(());
        };
        if let Some(art) = self.placeholder_art_gate(&snapshot, &milestone)?
            && units::index_of(
                milestone.spec.prompt.units(),
                &units::units("ART NOT PRODUCED"),
                0,
            )
            .is_none()
        {
            set(campaign, milestone_id, &["prompt"], |m| {
                m.spec.prompt.push(&format!("\n\n{art}").into());
            });
        }
        self.call_submit_current_milestone(campaign, Some(count_attempt))
    }

    /// Marks a spent milestone failed, with the excerpt and this run's gap.
    fn close_spent(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        output: &JsString,
    ) -> Result<(), Error> {
        // THE GAP, OUT OF THE FULL OUTPUT. THIS RUN'S gap, not the history of them.
        set(campaign, milestone_id, &["status", "resultExcerpt"], |m| {
            m.status = MilestoneStatus::Failed;
            m.evidence.result_excerpt = Some(tail(output, 500));
        });
        let gap = capability_gap_in(output)?;
        set(campaign, milestone_id, &["capabilityGap"], |m| {
            m.evidence.capability_gap = gap;
        });
        Ok(())
    }

    async fn move_to_next_gap(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        ending: &Ending,
    ) -> Result<bool, Error> {
        if !milestone_id.starts_with("mcov") {
            return Ok(false);
        }
        let next = campaign.with(|c| {
            super::super::ledger_pass::index_of(c.current_milestone + 1.0)
                .and_then(|at| c.milestones.get(at))
                .filter(|m| m.status == MilestoneStatus::Pending && m.spec.id.starts_with("mcov"))
                .map(|m| (m.spec.id.clone(), m.spec.title.clone()))
        });
        let Some((next_id, next_title)) = next else {
            return Ok(false);
        };
        self.close_spent(campaign, milestone_id, &ending.output)?;
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(true);
        };
        campaign.with(|c| c.current_milestone += 1.0);
        self.persist(campaign, false)?;
        let id = campaign.with(|c| c.id.clone());
        warn(
            "Gap sprint spent its attempts — moving to the next gap",
            [
                ("id", id.clone().into()),
                ("milestone", milestone_id.into()),
                ("next", next_id.into()),
            ],
        );
        let line = joined(&[
            "❌ ".into(),
            milestone.spec.title,
            format!(
                " — {} after {} attempts; it stays open in the delivery report. Moving on to **",
                ending.status.as_str(),
                number_to_string(milestone.budgets.attempts)
            )
            .into(),
            next_title,
            "**.".into(),
        ]);
        self.tell(campaign, line).await;
        self.resubmit_soon(&id);
        Ok(true)
    }

    async fn stop_or_revive(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        ending: Ending,
    ) -> Result<(), Error> {
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(());
        };
        set(campaign, milestone_id, &["status"], |m| {
            m.status = MilestoneStatus::Failed;
        });
        let last_error = joined(&[
            milestone.spec.title.clone(),
            format!(
                " {} after {} attempts: ",
                ending.status.as_str(),
                number_to_string(milestone.budgets.attempts)
            )
            .into(),
            head(&ending.output, 200),
        ]);
        campaign.with(|c| {
            c.state = CampaignState::Failed;
            c.last_error = Some(last_error);
        });
        // A stop caused by a full provider outage is a scheduled wait, not a defeat.
        let wait_ms = all_providers_cooling_down_ms(&self.health);
        if wait_ms > 0.0
            || self.outage_caused(&ending.output, wait_ms, milestone_id, campaign)?
            || ending.keyed_outage
        {
            return self.park_for_outage(campaign, milestone_id, wait_ms).await;
        }
        if self
            .deliver_partial(campaign, milestone_id, &ending)
            .await?
        {
            return Ok(());
        }
        // AN ORDINARY FAILURE IS NOT THE END: bounded self-revival.
        if !self.stop_was_deliberate(campaign, milestone_id, ending.status) {
            let cause = campaign
                .with(|c| c.last_error.clone())
                .unwrap_or_else(|| ending.output.clone());
            let cell = campaign.clone();
            if self
                .self_revive_implementation(&cell, milestone_id, ending.status.as_str(), &cause)
                .await?
            {
                return Ok(());
            }
        }
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(());
        };
        let status = ending.status.as_str();
        let error = campaign.with(|c| c.last_error.clone()).unwrap_or_else(|| {
            joined(&[milestone.spec.title.clone(), format!(" {status}").into()])
        });
        let error = head(&joined(&["NOT DELIVERED — ".into(), error]), 600);
        campaign.with(|c| {
            c.auto_revive_at = None;
            c.last_error = Some(error.clone());
            // The stop line below IS this campaign's last word.
            c.delivery.delivery_reported = Some(false);
        });
        self.persist(campaign, false)?;
        let revives = campaign.with(|c| c.delivery.implementation_revives.unwrap_or(0.0));
        let line = joined(&[
            "❌ Campaign stopped: **".into(),
            milestone.spec.title,
            format!(
                "** ended {status} after {} attempts, and {} self-revival(s) with a changed approach did not get past it.\nCause: ",
                number_to_string(milestone.budgets.attempts),
                number_to_string(revives)
            )
            .into(),
            error,
            format!("\nReply **{DEVAM}** to revive it with a fresh attempt budget.").into(),
        ]);
        self.report_and_record(campaign, line).await
    }

    async fn park_for_outage(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        wait_ms: f64,
    ) -> Result<(), Error> {
        let delay_ms = sb_js::number::js_max(wait_ms, 60_000.0) + 60_000.0;
        let at = date_now() + delay_ms;
        campaign.with(|c| c.auto_revive_at = Some(at));
        self.persist(campaign, false)?;
        let (id, at) = campaign.with(|c| (c.id.clone(), c.auto_revive_at));
        self.schedule_auto_revive(&id, delay_ms, at);
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(());
        };
        let last_error = campaign.with(|c| c.last_error.clone().unwrap_or_default());
        let line = joined(&[
            "⏸️ Campaign paused by a provider outage at **".into(),
            milestone.spec.title,
            "**.\nCause: ".into(),
            self.outage_cause(&last_error),
            "\nSelf-revival armed for ".into(),
            self.locale_time(campaign.with(|c| c.auto_revive_at).unwrap_or(f64::NAN))
                .into(),
            format!(" (when the provider chain recovers). Reply **{DEVAM}** to revive sooner.")
                .into(),
        ]);
        self.tell(campaign, line).await;
        Ok(())
    }

    /// PARTIAL DELIVERY: a coverage round ran out of attempts and every planned milestone is
    /// green. True when this settled the campaign.
    async fn deliver_partial(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        ending: &Ending,
    ) -> Result<bool, Error> {
        let on = self.scope_gate_mode == ScopeGateMode::On;
        let all_planned_settled = campaign.with(|c| {
            let planned: Vec<_> = c
                .milestones
                .iter()
                .filter(|m| !m.spec.id.starts_with("mcov") && !m.spec.id.starts_with("mfinal"))
                .collect();
            !planned.is_empty()
                && planned.iter().all(|m| {
                    m.status == MilestoneStatus::Green || (on && m.evidence.parked.is_some())
                })
        });
        if !milestone_id.starts_with("mcov")
            || ending.status == TaskStatus::Cancelled
            || !all_planned_settled
        {
            return Ok(false);
        }
        // QUEUED REQUIREMENTS COME FIRST.
        let still_queued = campaign.with(|c| {
            let queued = c.delivery.pending_coverage_gaps.clone().unwrap_or_default();
            let unscheduled = unscheduled_gaps(&queued, &c.milestones, false)?;
            with_repair_budget(&unscheduled, &c.milestones).map(|b| b.schedulable)
        })?;
        if !still_queued.is_empty() {
            self.drain_queued_gaps(campaign, milestone_id, still_queued, &ending.output)
                .await?;
            return Ok(true);
        }
        if !campaign.with(|c| c.milestones.iter().any(|m| m.spec.id.starts_with("mfinal"))) {
            self.append_final_proof(campaign).await?;
            return Ok(true);
        }
        // A PENDING FINAL PROOF SPRINT IS RUN, not stepped over.
        let pending = campaign.with(|c| self.next_outstanding_milestone(c, milestone_id));
        if pending >= 0.0 {
            self.run_pending_final(campaign, milestone_id, pending, &ending.output)
                .await?;
            return Ok(true);
        }
        self.close_partial(campaign, milestone_id).await?;
        Ok(true)
    }

    async fn drain_queued_gaps(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        mut queued: Vec<JsString>,
        output: &JsString,
    ) -> Result<(), Error> {
        let ids: Vec<String> =
            campaign.with(|c| c.milestones.iter().map(|m| m.spec.id.clone()).collect());
        let round = next_gap_round(&ids);
        let rest = queued.split_off(queued.len().min(MAX_GAP_SPRINTS_PER_ROUND));
        let taken = queued;
        let left = rest.len();
        campaign.with(|c| c.delivery.pending_coverage_gaps = (!rest.is_empty()).then_some(rest));
        self.close_spent(campaign, milestone_id, output)?;
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(());
        };
        let mut sprints = Vec::new();
        for (i, item) in taken.iter().enumerate() {
            let snapshot = campaign.with(|c| c.campaign.clone());
            sprints.push(self.gap_sprint(&snapshot, round, i, item)?);
        }
        // BEFORE the final proof sprint, never after it.
        campaign.with(|c| self.schedule_before_final(c, sprints));
        campaign.with(|c| {
            c.state = CampaignState::Executing;
            c.last_error = None;
        });
        // The exhausted lineage is retired before its successor starts.
        self.cancel_live_lineages(campaign, "superseded by the next coverage sprint", true)?;
        self.persist(campaign, false)?;
        self.call_submit_current_milestone(campaign, None)?;
        info(
            "Draining queued coverage gaps before the final proof sprint",
            [
                ("id", campaign.with(|c| c.id.clone()).into()),
                ("scheduled", (taken.len() as f64).into()),
                ("stillQueued", (left as f64).into()),
            ],
        );
        let line = joined(&[
            "⚠️ ".into(),
            milestone.spec.title,
            format!(
                " ended without closing its gap. {} requirement(s) the audit named still have no sprint — running them now.",
                taken.len()
            )
            .into(),
        ]);
        self.tell(campaign, line).await;
        Ok(())
    }

    async fn append_final_proof(&self, campaign: &CampaignCell) -> Result<(), Error> {
        let gaps: Vec<JsString> = campaign.with(|c| {
            c.milestones
                .iter()
                .filter(|m| m.spec.id.starts_with("mcov") && m.status != MilestoneStatus::Green)
                .map(|m| m.spec.title.clone())
                .collect()
        });
        // The same batch the coordinator asks for.
        let sessions = self
            .player_run_spec(Some(campaign), None)?
            .sessions
            .unwrap_or_else(|| "all".into());
        let final_id = campaign.with(|c| format!("mfinal-{}", c.milestones.len() + 1));
        let named = if gaps.is_empty() {
            JsString::new()
        } else {
            joined(&[
                " Unclosed coverage gaps stay named in the report: ".into(),
                join(&gaps[..gaps.len().min(4)], "; "),
                ".".into(),
            ])
        };
        let prompt = joined(&[
            format!(
                "FINAL DELIVERY PROOFS: the coverage remediation ended and the game as it is NOW must be proven, not the game an earlier sprint saw. Run unity_verify_change (compile), run unity_playmode_verify with no filter (the FULL PlayMode suite, UNFILTERED), run unity_playthrough with sessions \"{sessions}\" and capture frames, then run unity_build_player. Fix only what these measurements name. Do NOT audit; the tools' own output is the report."
            )
            .into(),
            named,
            format!(
                "\n\n{REQUIRED_EVIDENCE_PREFIX} unity_verify_change; unity_playmode_verify unfiltered=\"true\"; unity_playthrough sessions=\"{sessions}\"; unity_build_player"
            )
            .into(),
        ]);
        let mut proof = sb_acceptance::campaign::model::CampaignMilestone {
            spec: Default::default(),
            status: MilestoneStatus::Pending,
            evidence: Default::default(),
            budgets: Default::default(),
            stored: Default::default(),
        };
        proof.spec.id = final_id;
        proof.spec.title = "Final delivery proofs".into();
        proof.spec.prompt = prompt;
        proof.spec.visual_gate_armed = Some(true);
        proof.budgets.attempts = 0.0;
        campaign.with(|c| {
            c.freeze_milestone_order();
            c.milestones.push(proof);
            c.current_milestone = c.milestones.len() as f64 - 1.0;
            let at = c.milestones.len() - 1;
            c.order_milestone_keys(
                at,
                &[
                    "id",
                    "title",
                    "prompt",
                    "status",
                    "attempts",
                    "visualGateArmed",
                ],
            );
            c.state = CampaignState::Executing;
            c.last_error = None;
        });
        self.persist(campaign, false)?;
        // The abandoned remediation lineage is retired first.
        self.cancel_live_lineages(campaign, "superseded by the final proof sprint", true)?;
        // Submit BEFORE announcing.
        self.call_submit_current_milestone(campaign, None)?;
        let count = if gaps.is_empty() {
            "its".to_owned()
        } else {
            gaps.len().to_string()
        };
        self.tell(
            campaign,
            format!(
                "⚠️ Coverage remediation ended without closing {count} gap(s). The game is NOT delivered on that alone — a final proof sprint runs the whole delivery gate on the tree as it is now."
            )
            .into(),
        )
        .await;
        Ok(())
    }

    async fn run_pending_final(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        pending: f64,
        output: &JsString,
    ) -> Result<(), Error> {
        self.close_spent(campaign, milestone_id, output)?;
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(());
        };
        // THE FINAL PROOF RUNS LAST.
        let final_id = campaign.with(|c| {
            let at = pending as usize;
            let mut index = at;
            c.freeze_milestone_order();
            if c.milestones[at].spec.id.starts_with("mfinal") && at != c.milestones.len() - 1 {
                let moved = c.milestones.remove(at);
                c.milestones.push(moved);
                index = c.milestones.len() - 1;
            }
            c.current_milestone = index as f64;
            c.state = CampaignState::Executing;
            c.last_error = None;
            c.milestones[index].spec.id.clone()
        });
        set(campaign, &final_id, &["status", "attempts"], |m| {
            m.status = MilestoneStatus::Pending;
            m.budgets.attempts = 0.0;
        });
        self.cancel_live_lineages(campaign, "superseded by the final proof sprint", true)?;
        self.persist(campaign, false)?;
        self.call_submit_current_milestone(campaign, None)?;
        info(
            "Coverage remediation ended — running the pending final proof sprint",
            [
                ("id", campaign.with(|c| c.id.clone()).into()),
                ("milestone", final_id.into()),
            ],
        );
        let line = joined(&[
            "⚠️ ".into(),
            milestone.spec.title,
            " ended without closing its gap. The final proof sprint runs the whole delivery gate on the tree as it is now.".into(),
        ]);
        self.tell(campaign, line).await;
        Ok(())
    }

    /// Delivering with unclosed gaps: the tree being delivered is measured.
    async fn close_partial(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
    ) -> Result<(), Error> {
        let snapshot = campaign.with(|c| c.campaign.clone());
        let structure = self.measure_delivery_structure(&snapshot)?;
        let refusal = structure.refusal.clone();
        let mut lines = structure.lines;
        let refused = refusal.is_some();
        if let Some(refusal) = refusal.as_ref() {
            lines.insert(0, format!("REFUSAL STANDS at delivery: {refusal}").into());
        }
        set(
            campaign,
            milestone_id,
            &["structureFindings", "structureRefused"],
            |m| {
                m.evidence.structure_findings = Some(lines);
                m.evidence.structure_refused = Some(refused);
            },
        );
        if let Some(refusal) = refusal.as_ref() {
            let error = joined(&[
                "NOT DELIVERED — ".into(),
                head(&refusal.as_str().into(), 200),
            ]);
            campaign.with(|c| c.last_error = Some(error));
        }
        // A LADDER WITH AN UNPROVEN FINAL IS NOT A DELIVERY.
        let unproven = campaign.with(|c| {
            c.milestones
                .iter()
                .find(|m| m.spec.id.starts_with("mfinal") && m.status != MilestoneStatus::Green)
                .map(|m| (m.spec.title.clone(), m.budgets.attempts))
        });
        if let Some((title, attempts)) = unproven.as_ref()
            && !refused
        {
            let error = joined(&[
                "NOT DELIVERED — ".into(),
                title.clone(),
                format!(
                    " never passed the delivery gate ({} attempt(s)); the structural check alone does not deliver a game.",
                    number_to_string(*attempts)
                )
                .into(),
            ]);
            campaign.with(|c| c.last_error = Some(error));
        }
        // …AND THE REQUIREMENTS NOBODY CLOSED.
        let outstanding = {
            let (this, cell) = (self.rc(), campaign.clone());
            sb_rt::start(async move { this.open_requirements(&cell).await }).await?
        };
        let open = outstanding.open;
        if !open.is_empty() && !refused && unproven.is_none() {
            let named = requirement_texts(&open[..open.len().min(2)])?;
            let text = join(&named, "; ");
            let text = js(sl(text.units(), 0, text.units().len().min(600)).to_vec());
            let error = joined(&[
                format!(
                    "NOT DELIVERED — {} GDD requirement(s) no sprint closed: ",
                    open.len()
                )
                .into(),
                text,
            ]);
            campaign.with(|c| c.last_error = Some(error));
        }
        // A STOP RECORDED WHILE THIS PATH WAS SETTLING is not a delivery either.
        let id = campaign.with(|c| c.id.clone());
        let stopped = self.stored_stop(&id)?;
        if stopped {
            campaign.with(|c| {
                c.last_error = Some(
                    "NOT DELIVERED — the campaign was stopped while its last sprint was settling"
                        .into(),
                );
            });
        }
        let failed = refused || unproven.is_some() || !open.is_empty() || stopped;
        let state = if failed {
            CampaignState::Failed
        } else {
            CampaignState::Done
        };
        campaign.with(|c| {
            c.state = state;
            c.delivery.delivery_reported = Some(false);
        });
        self.persist(campaign, false)?;
        self.cancel_live_lineages(
            campaign,
            if refused {
                "campaign stopped short of delivery"
            } else {
                "campaign delivered"
            },
            refused,
        )?;
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(());
        };
        warn(
            "Delivering with unclosed GDD gaps — remediation sprint spent its attempts",
            [
                ("id", id.into()),
                ("milestone", milestone_id.into()),
                ("attempts", milestone.budgets.attempts.into()),
                ("state", state.as_str().into()),
                ("structureRefused", sb_js::json::Value::Bool(refused)),
            ],
        );
        {
            let (this, cell) = (self.rc(), campaign.clone());
            sb_rt::start(async move { this.review_outcome(&cell).await }).await?;
        }
        let report = self.delivery_report(campaign, true).await?;
        self.report_and_record(campaign, report).await
    }
}
