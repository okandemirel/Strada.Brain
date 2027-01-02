//! Retiring lineages, self-revival, its timers and the resume after a restart.

use crate::campaign::campaign_manager::assign::assign_milestone;
use crate::campaign::campaign_manager::transition::{held, held_index, held_mut};
use sb_acceptance::campaign::model::{CampaignState, MilestoneStatus};
use sb_contracts::AppError;
use sb_contracts::tasks::types::{ACTIVE_STATUSES, TaskCancelReason, TaskStatus};
use sb_js::{JsString, trim_units};
use sb_providers::agents::providers::provider_outage::{
    all_providers_cooling_down_ms, describe_provider_outage,
};
use sb_rt::{Owned, date_now, set_timeout, start};
use sb_tasks::tasks::auto_resume::strip_retry_machinery;

use super::coverage::{max2, min2};
use super::manager::{info, warn};
use super::settle::time_box::strip_time_box_directives;
use super::transition::{current_milestone, joined};
use super::{CLAUSE_START, CampaignCell, CampaignManager};
use crate::Error;
use crate::re::{Rx, js_regex};
use crate::units::{index_of, js, sl};

/// How long before a self-revived implementation failure tries again.
pub const IMPLEMENTATION_REVIVE_DELAY_MS: f64 = 5.0 * 60_000.0;
/// A provider failure this recent explains an inactivity stop.
pub const RECENT_PROVIDER_FAILURE_MS: f64 = 30.0 * 60_000.0;
pub const MAX_IMPLEMENTATION_REVIVES: f64 = 2.0;

js_regex!(PROVIDER_UNAVAILABLE, r"blocked:provider_unavailable", "i");
// The provider chain's own verdict that every member is unusable.
js_regex!(
    CHAIN_EXHAUSTED_RE,
    &format!("{CLAUSE_START}All providers failed or unavailable"),
    "im"
);
// The executor's own inactivity stop, as its own clause.
js_regex!(
    EXECUTOR_STALL_RE,
    &format!(
        "{CLAUSE_START}(?:[A-Za-z ]{{0,40}}\\b)?(?:stalled without making progress|made no progress for \\d+ms)"
    ),
    "im"
);
js_regex!(TURKISH_STALL_RE, r"Görev ilerleme kaydetmeden takıldı", "i");
js_regex!(PROVIDER_WORDS, r"provider|cooldown|quota|rate.?limit", "i");
// The revival tail, kept to exactly one copy however many revivals happen.
js_regex!(
    REVIVE_TAIL_RE,
    r"\n\nA ROUND OF ATTEMPTS ENDED[\s\S]*?keep whatever already works\.",
    "g"
);

/// Whether a settlement was the provider chain's fault. `ms_since_provider_failure` is
/// infinity when no failure is on record.
pub fn is_outage_caused_settle(
    output: &JsString,
    cooling_ms: f64,
    ms_since_provider_failure: f64,
    failures_during_attempt: f64,
) -> Result<bool, Error> {
    let output = output.units();
    if output.is_empty() {
        return Ok(false);
    }
    if PROVIDER_UNAVAILABLE.test(output)? || CHAIN_EXHAUSTED_RE.test(output)? {
        return Ok(true);
    }
    if (EXECUTOR_STALL_RE.test(output)? || TURKISH_STALL_RE.test(output)?)
        && (ms_since_provider_failure <= RECENT_PROVIDER_FAILURE_MS
            || failures_during_attempt > 0.0)
    {
        return Ok(true);
    }
    Ok(PROVIDER_WORDS.test(output)? && cooling_ms > 0.0)
}

/// The keys a revival assigns, in the original's order.
const REVIVE_ASSIGNS: [&str; 14] = [
    "attempts",
    "status",
    "visualEvidenceBounced",
    "noWorkBounced",
    "deliveryVerificationBounced",
    "artBounced",
    "prosOnlyBounced",
    "structureRefused",
    "deliveryVerificationBounces",
    "sceneHygieneBounces",
    "deliveryProofsMissing",
    "startedAtMs",
    "attemptStartedAtMs",
    "timeBoxEscalations",
];

fn superseded(recoverable: bool) -> Option<TaskCancelReason> {
    recoverable.then_some(TaskCancelReason::Superseded)
}

fn finished(status: TaskStatus) -> bool {
    matches!(status, TaskStatus::Completed | TaskStatus::Cancelled)
}

impl CampaignManager {
    /// Cancel the root of a task's retry/replan lineage, so every future descendant inherits
    /// a cancelled ancestor.
    fn cancel_lineage_root_of(&self, task_id: &str, reason: Option<TaskCancelReason>) {
        // An unreadable lineage is left as it is.
        let _ = (|| -> Result<(), AppError> {
            let manager = &self.task_manager;
            let mut root_id = manager.find_lineage_root_id(task_id)?;
            if root_id.as_deref().unwrap_or_default().is_empty() {
                let mut current = manager.get_status(task_id)?;
                let mut depth = 0;
                while depth < 50 {
                    let Some(parent_id) = current
                        .as_ref()
                        .and_then(|t| t.parent_id.clone())
                        .filter(|p| !p.is_empty())
                    else {
                        break;
                    };
                    let Some(parent) = manager.get_status(&parent_id)? else {
                        break;
                    };
                    current = Some(parent);
                    depth += 1;
                }
                root_id = current.map(|t| t.id);
            }
            let Some(root_id) = root_id.filter(|r| !r.is_empty() && r != task_id) else {
                return Ok(());
            };
            if manager
                .get_status(&root_id)?
                .is_some_and(|root| !finished(root.status))
            {
                manager.cancel(&root_id, reason)?;
            }
            Ok(())
        })();
    }

    /// Retire the campaign's live lineages. `recoverable` marks a retirement the campaign can
    /// come back from.
    pub(crate) fn cancel_live_lineages(
        &self,
        campaign: &CampaignCell,
        reason: &str,
        recoverable: bool,
    ) -> Result<(), Error> {
        let cancel_reason = superseded(recoverable);
        let (id, chat_id, milestones) =
            campaign.with(|c| (c.id.clone(), c.chat_id.clone(), c.milestones.clone()));
        // A campaign persisted before ownership was recorded has no ledger: the prompt scan
        // is the only way to find its lineages, used ONLY for those milestones.
        let keys: Vec<&[u16]> = milestones
            .iter()
            .filter(|m| {
                m.evidence.task_id.is_some()
                    && m.evidence
                        .task_ids
                        .as_deref()
                        .unwrap_or_default()
                        .is_empty()
                    && m.spec.prompt.len() > 24
            })
            .map(|m| trim_units(m.spec.prompt.units()))
            .collect();
        if !keys.is_empty() {
            // A listing that cannot be read ends the scan.
            for task in self
                .task_manager
                .list_tasks(&chat_id, 50.0)
                .unwrap_or_default()
            {
                if finished(task.status) {
                    continue;
                }
                // The prompt must OPEN the task, not appear somewhere inside it.
                let prompt = trim_start(task.prompt.units());
                if !keys.iter().any(|key| prompt.starts_with(key)) {
                    if keys.iter().any(|key| index_of(prompt, key, 0).is_some()) {
                        info(
                            "A task quotes a legacy milestone's prompt but does not begin with it — left alone",
                            [
                                ("id", id.as_str().into()),
                                ("taskId", task.id.as_str().into()),
                            ],
                        );
                    }
                    continue;
                }
                self.cancel_lineage_root_of(&task.id, cancel_reason);
                if self.task_manager.cancel(&task.id, cancel_reason).is_ok() {
                    info(
                        "Retired a legacy campaign lineage found by its prompt",
                        [
                            ("id", id.as_str().into()),
                            ("taskId", task.id.as_str().into()),
                        ],
                    );
                }
            }
        }
        for milestone in &milestones {
            for owned in milestone.evidence.task_ids.as_deref().unwrap_or_default() {
                if milestone.evidence.task_id.as_ref() == Some(owned) {
                    continue; // the live one is retired below
                }
                // The root, the task itself, and every live descendant.
                self.cancel_lineage_root_of(owned, cancel_reason);
                if self.task_manager.cancel(owned, cancel_reason).is_err() {
                    continue;
                }
                for task in self
                    .task_manager
                    .list_live_in_lineage(owned)
                    .unwrap_or_default()
                {
                    let _ = self.task_manager.cancel(&task.id, cancel_reason);
                }
            }
        }
        for milestone in &milestones {
            let Some(task_id) = milestone
                .evidence
                .task_id
                .as_deref()
                .filter(|t| !t.is_empty())
            else {
                continue;
            };
            // EVERY live task of the lineage, not only its newest tip.
            if let Ok(live) = self.task_manager.list_live_in_lineage(task_id) {
                for task in &live {
                    let _ = self.task_manager.cancel(&task.id, cancel_reason);
                }
                if !live.is_empty() {
                    info(
                        "Retired every live task of a milestone's lineage",
                        [
                            ("id", id.as_str().into()),
                            ("milestone", milestone.spec.id.as_str().into()),
                            ("retired", (live.len() as f64).into()),
                            ("recoverable", recoverable.into()),
                        ],
                    );
                }
            }
            let Ok(tip) = self.task_manager.find_latest_lineage_task(task_id) else {
                continue;
            };
            let Some(tip_id) = tip.map(|t| t.id).filter(|t| !t.is_empty()) else {
                continue;
            };
            if self.task_manager.cancel(&tip_id, cancel_reason).is_ok() {
                info(
                    "Cancelled a live lineage of a terminal campaign",
                    [
                        ("id", id.as_str().into()),
                        ("milestone", milestone.spec.id.as_str().into()),
                        ("taskId", tip_id.as_str().into()),
                        ("reason", reason.into()),
                    ],
                );
            }
        }
        Ok(())
    }

    /// Give an exhausted milestone another round with a CHANGED APPROACH, up to
    /// [`MAX_IMPLEMENTATION_REVIVES`] times. True when a revival was armed.
    pub(crate) async fn self_revive_implementation(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        status: &str,
        cause: &JsString,
    ) -> Result<bool, Error> {
        let revives = campaign.with(|c| c.delivery.implementation_revives.unwrap_or(0.0)) + 1.0;
        if revives > MAX_IMPLEMENTATION_REVIVES {
            return Ok(false);
        }
        let stripped = strip_retry_machinery(cause);
        let delay_ms = self.implementation_revive_delay_ms;
        let (title, prompt) = campaign.with(|c| {
            c.delivery.implementation_revives = Some(revives);
            let reset = assign_milestone(c, milestone_id, &["status", "attempts"], |m| {
                m.status = MilestoneStatus::Pending;
                m.budgets.attempts = 0.0;
            });
            let Some(m) = reset.and_then(|()| held_mut(c, milestone_id)) else {
                return Ok((JsString::new(), None));
            };
            // EXACTLY ONE such tail survives.
            let prompt = REVIVE_TAIL_RE.sub(m.spec.prompt.units(), "")?;
            Ok::<_, Error>((m.spec.title.clone(), Some(prompt)))
        })?;
        if let Some(prompt) = prompt {
            let mut prompt = js(prompt);
            prompt.push_str(&format!("\n\nA ROUND OF ATTEMPTS ENDED {status} on: "));
            prompt.push(&js(sl(stripped.units(), 0, 300).to_vec()));
            prompt.push_str(
                ". Do NOT repeat that approach — take a different route to the same requirement (a smaller step, a different order, \
or a different implementation), and keep whatever already works.",
            );
            campaign.with(|c| {
                if let Some(m) = held_mut(c, milestone_id) {
                    m.spec.prompt = prompt;
                }
            });
        }
        // The state stays `failed` until the revival timer fires.
        let due = date_now() + delay_ms;
        let id = campaign.with(|c| {
            c.state = CampaignState::Failed;
            c.auto_revive_at = Some(due);
            c.id.clone()
        });
        self.persist(campaign, false)?;
        let due = campaign.with(|c| c.auto_revive_at);
        self.schedule_auto_revive(&id, delay_ms, due);
        warn(
            "Campaign self-reviving an implementation failure with a changed approach",
            [
                ("id", id.as_str().into()),
                ("milestone", milestone_id.into()),
                ("revives", revives.into()),
                ("cause", js(sl(cause.units(), 0, 200).to_vec()).into()),
            ],
        );
        let reason = campaign
            .with(|c| c.last_error.clone())
            .unwrap_or_else(|| cause.clone());
        let minutes =
            max2(Some(1.0), Some(sb_js::number::round(delay_ms / 60_000.0))).unwrap_or_default();
        let line = joined(&[
            "🔁 **".into(),
            title,
            format!("** ran out of attempts ({status}). Cause: ").into(),
            reason,
            format!(
                "\nRetrying with a changed approach in {} min (self-revival {} of {}).",
                sb_js::number::number_to_string(minutes),
                sb_js::number::number_to_string(revives),
                sb_js::number::number_to_string(MAX_IMPLEMENTATION_REVIVES),
            )
            .into(),
        ]);
        self.tell(campaign, line).await;
        Ok(true)
    }

    /// The stable root of this task's lineage, or the task itself.
    pub(crate) fn lineage_root_of(&self, task_id: &str) -> String {
        self.readable_lineage_root_of(task_id)
            .unwrap_or_else(|| task_id.to_owned())
    }

    /// `rootOf`: [`Self::lineage_root_of`], but none for a lineage that cannot be read.
    pub(crate) fn readable_lineage_root_of(&self, task_id: &str) -> Option<String> {
        let root = self.task_manager.find_lineage_root_id(task_id).ok()?;
        Some(root.unwrap_or_else(|| task_id.to_owned()))
    }

    /// Was this lineage stopped BY A PERSON? An unreadable lineage is not a stop order.
    pub(crate) fn lineage_was_cancelled_on_purpose(&self, task_id: &str) -> bool {
        (|| -> Result<bool, AppError> {
            let manager = &self.task_manager;
            // THE WHOLE LINEAGE TREE, not the path between two nodes.
            if manager.lineage_has_deliberate_stop(task_id)? {
                return Ok(true);
            }
            // From the tip and from the milestone's own task, upward.
            let mut seen = std::collections::HashSet::new();
            let tip = manager.find_latest_lineage_task(task_id)?.map(|t| t.id);
            let mut pending = vec![task_id.to_owned()];
            if let Some(tip) = tip.filter(|t| !t.is_empty() && t != task_id) {
                pending.insert(0, tip);
            }
            while seen.len() < 1000 {
                let Some(id) = pending.pop() else { break };
                if !seen.insert(id.clone()) {
                    continue;
                }
                let Some(row) = manager.get_status(&id)? else {
                    continue;
                };
                if row.status == TaskStatus::Cancelled
                    && row.cancel_reason == Some(TaskCancelReason::User)
                {
                    return Ok(true);
                }
                if let Some(parent) = row.parent_id.filter(|p| !p.is_empty()) {
                    pending.push(parent);
                }
            }
            Ok(false)
        })()
        .unwrap_or(false)
    }

    /// Reset the current milestone's budget and resubmit it (revive core).
    pub(crate) async fn revive_at_current_milestone(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
    ) -> Result<(), Error> {
        // Stop whatever is still alive on the old lineage first.
        let task_id = campaign
            .with(|c| held(c, milestone_id).and_then(|m| m.evidence.task_id.clone()))
            .filter(|t| !t.is_empty());
        if let Some(task_id) = task_id {
            let tip = self
                .task_manager
                .find_latest_lineage_task(&task_id)?
                .map(|t| t.id);
            if let Some(tip) = tip.filter(|t| !t.is_empty()) {
                let _ = self
                    .task_manager
                    .cancel(&tip, Some(TaskCancelReason::Superseded));
            }
        }
        let title = campaign.with(|c| {
            let mut title = JsString::new();
            let at = held_index(c, milestone_id);
            c.freeze_milestone_order();
            if let Some(m) = held_mut(c, milestone_id) {
                m.budgets.attempts = 0.0;
                m.status = MilestoneStatus::Pending;
                // Fresh budget = fresh gates, the counters the gates read included.
                m.budgets.visual_evidence_bounced = Some(false);
                m.budgets.no_work_bounced = Some(false);
                m.budgets.delivery_verification_bounced = Some(false);
                m.budgets.art_bounced = Some(false);
                m.budgets.pros_only_bounced = Some(false);
                m.evidence.structure_refused = Some(false);
                m.spec.prompt = strip_time_box_directives(&m.spec.prompt)?;
                m.budgets.delivery_verification_bounces = Some(0.0);
                m.budgets.scene_hygiene_bounces = Some(0.0);
                m.evidence.delivery_proofs_missing = None;
                m.evidence.started_at_ms = None;
                m.evidence.attempt_started_at_ms = None;
                m.budgets.time_box_escalations = Some(0.0);
                title = m.spec.title.clone();
            }
            if let Some(at) = at {
                c.order_milestone_keys(at, &REVIVE_ASSIGNS);
            }
            c.state = CampaignState::Executing;
            c.last_error = None;
            c.auto_revive_at = None;
            Ok::<_, Error>(title)
        })?;
        self.persist(campaign, false)?;
        // ONLY THE DETERMINISTIC READ before the submit.
        let ledger = self.call_ensure_ledger_read(campaign)?;
        if ledger.changed {
            self.persist(campaign, false)?;
        }
        // TOLD AFTER THE SUBMIT: the messenger has no deadline.
        self.call_submit_current_milestone(campaign, None)?;
        let (running, at, total, id) = campaign.with(|c| {
            (
                current_milestone(c).is_some_and(|m| m.status == MilestoneStatus::Running),
                c.current_milestone,
                c.milestones.len(),
                c.id.clone(),
            )
        });
        let mut lines = Vec::new();
        if running {
            lines.push(joined(&[
                "Reviving the campaign at **".into(),
                title,
                format!(
                    "** (sprint {}/{total}) with a fresh attempt budget.",
                    sb_js::number::number_to_string(at + 1.0)
                )
                .into(),
            ]));
        }
        if let Some(note) = ledger.note.filter(|n| !n.is_empty()) {
            lines.push(note);
        }
        if !lines.is_empty() {
            self.tell(campaign, sb_js::js_join(&lines, "\n\n")).await;
        }
        self.call_complete_ledger_pass_after_submit(id).await
    }

    /// The Cause line of an outage pause: the outage is the cause, what the run was saying is
    /// context.
    pub(crate) fn outage_cause(&self, detail: &JsString) -> JsString {
        let outage = describe_provider_outage(&self.health, None);
        if outage.is_empty() {
            return detail.clone();
        }
        let trimmed = trim_units(detail.units());
        if trimmed.is_empty() {
            return outage.into();
        }
        joined(&[
            format!("{outage}.\nWhat the run was doing when it hit: ").into(),
            js(trimmed.to_vec()),
        ])
    }

    /// Re-submit the campaign's current milestone on the next tick.
    pub(crate) fn resubmit_soon(&self, campaign_id: &str) {
        let (this, id) = (self.rc(), campaign_id.to_owned());
        set_timeout(sb_js::timer_delay(0.0), move || {
            let resubmit = || -> Result<(), Error> {
                if !this.storage.is_open() {
                    return Ok(());
                }
                let Some(fresh) = this.storage.get(&id)? else {
                    return Ok(());
                };
                if fresh.state != CampaignState::Executing {
                    return Ok(());
                }
                this.call_submit_current_milestone(&Owned::new(fresh), None)
            };
            if let Err(error) = resubmit() {
                warn(
                    "Deferred milestone resubmit failed",
                    [
                        ("id", id.as_str().into()),
                        ("error", error.message().into()),
                    ],
                );
            }
        })
        .unref();
    }

    pub(crate) fn schedule_auto_revive(
        &self,
        campaign_id: &str,
        delay_ms: f64,
        expected_at: Option<f64>,
    ) {
        let (this, id) = (self.rc(), campaign_id.to_owned());
        set_timeout(sb_js::timer_delay(delay_ms), move || {
            sb_rt::detach("auto revive", async move {
                if let Err(error) = this.auto_revive(&id, expected_at).await {
                    warn(
                        "Campaign self-revival failed",
                        [
                            ("id", id.as_str().into()),
                            ("error", error.message().into()),
                        ],
                    );
                }
                Ok(())
            });
        })
        .unref();
    }

    /// What the revival timer runs.
    async fn auto_revive(&self, campaign_id: &str, expected_at: Option<f64>) -> Result<(), Error> {
        let Some(fresh) = self.storage.get(campaign_id)? else {
            return Ok(());
        };
        let due = fresh.auto_revive_at.unwrap_or(0.0);
        if fresh.state != CampaignState::Failed || !truthy_number(due) {
            return Ok(());
        }
        let fresh = Owned::new(fresh);
        // A CANCELLED LINEAGE OUTRANKS THE APPOINTMENT.
        let (parked, parked_task) = fresh.with(|c| {
            let parked = current_milestone(c);
            (
                parked.map(|m| (m.spec.id.clone(), m.held_title())),
                parked
                    .and_then(|m| m.evidence.task_id.clone())
                    .or_else(|| c.draft_task_id.clone()),
            )
        });
        if parked_task.is_some_and(|t| !t.is_empty() && self.lineage_was_cancelled_on_purpose(&t)) {
            let (milestone, title) = parked.unwrap_or_else(|| ("draft".to_owned(), None));
            let title = title.unwrap_or_else(|| "the GDD draft".into());
            fresh.with(|c| {
                c.auto_revive_at = None;
                c.last_error = Some(joined(&[
                    "NOT DELIVERED — ".into(),
                    title,
                    " was cancelled while its retry was pending".into(),
                ]));
                c.delivery.delivery_reported = Some(true);
            });
            self.persist(&fresh, false)?;
            info(
                "Campaign self-revival abandoned — its lineage was cancelled on purpose",
                [("id", campaign_id.into()), ("milestone", milestone.into())],
            );
            return Ok(());
        }
        // …and the appointment must be THE one this timer was armed for.
        if let Some(expected) = expected_at.filter(|expected| due != *expected) {
            let armed_for = iso(expected)?;
            info(
                "Campaign self-revival timer is stale — a newer appointment stands",
                [
                    ("id", campaign_id.into()),
                    ("armedFor", armed_for.into()),
                    ("nowDue", iso(due)?.into()),
                ],
            );
            return Ok(());
        }
        let still_cooling = all_providers_cooling_down_ms(&self.health);
        if still_cooling > 0.0 {
            // Horizon moved (another quota hit while parked) — follow it.
            let next = date_now() + still_cooling + 60_000.0;
            fresh.with(|c| c.auto_revive_at = Some(next));
            self.persist(&fresh, false)?;
            let next = fresh.with(|c| c.auto_revive_at);
            self.schedule_auto_revive(campaign_id, still_cooling + 60_000.0, next);
            return Ok(());
        }
        let chat_id = fresh.with(|c| c.chat_id.clone());
        if self.has_active_for_chat(&chat_id)? || self.has_active_here()? {
            // SOMEONE ELSE HOLDS THE PROJECT: the appointment is postponed, not cancelled.
            let retry_in_ms = 5.0 * 60_000.0;
            let next = date_now() + retry_in_ms;
            fresh.with(|c| c.auto_revive_at = Some(next));
            self.persist(&fresh, false)?;
            let next = fresh.with(|c| c.auto_revive_at);
            self.schedule_auto_revive(campaign_id, retry_in_ms, next);
            info(
                "Campaign self-revival deferred — the project is busy, appointment re-armed",
                [
                    ("id", campaign_id.into()),
                    ("retryInMs", retry_in_ms.into()),
                ],
            );
            return Ok(());
        }
        let (id, milestone) = fresh.with(|c| {
            (
                c.id.clone(),
                current_milestone(c).map(|m| m.spec.id.clone()),
            )
        });
        let Some(milestone) = milestone else {
            fresh.with(|c| {
                c.last_error = None;
                c.auto_revive_at = None;
            });
            if self.is_idea_mode_before_approval(&fresh) {
                // Parked while drafting: back to the gate, or re-issue the DRAFT.
                info(
                    "Campaign self-revival — back to the GDD approval gate",
                    [("id", id.into())],
                );
                let (this, cell) = (self.rc(), fresh.clone());
                return start(async move {
                    this.reenter_approval_gate(&cell, Some("Provider chain recovered"))
                        .await
                })
                .await;
            }
            // Failed before the ladder existed (planning outage): replan from the GDD.
            fresh.with(|c| c.state = CampaignState::Planning);
            self.persist(&fresh, false)?;
            info(
                "Campaign self-revival — provider chain recovered, replanning the ladder",
                [("id", id.as_str().into())],
            );
            self.tell(
                &fresh,
                "Provider chain recovered — replanning the milestone ladder from the GDD.".into(),
            )
            .await;
            self.launch_detached(id);
            return Ok(());
        };
        info(
            "Campaign self-revival — provider chain recovered",
            [("id", id.into()), ("milestone", milestone.as_str().into())],
        );
        let (this, cell) = (self.rc(), fresh.clone());
        start(async move { this.revive_at_current_milestone(&cell, &milestone).await }).await
    }

    /// Boot: re-attach campaigns that were active when the process stopped.
    pub async fn resume_active(&self) -> Result<(), Error> {
        let active = self.storage.list_active()?;
        for campaign in active.into_iter().filter(|c| self.is_ours(c)) {
            let id = campaign.id.clone();
            let (this, cell) = (self.rc(), Owned::new(campaign));
            if let Err(error) = start(async move { this.resume_one(&cell).await }).await {
                warn(
                    "Campaign resume failed",
                    [("id", id.into()), ("error", error.message().into())],
                );
            }
        }
        // A finished campaign must stop writing to the project, on every boot.
        let terminal = self.storage.list_recent_terminal(Some(50.0), false)?;
        for campaign in terminal.into_iter().filter(|c| self.is_ours(c)).take(10) {
            let state = campaign.state;
            self.cancel_live_lineages(
                &Owned::new(campaign),
                &format!("campaign already {}", state.as_str()),
                state == CampaignState::Failed,
            )?;
        }
        // A delivered game whose report never reached the chat is announced now.
        let unreported = self.storage.list_unreported_deliveries()?;
        for campaign in unreported.into_iter().filter(|c| self.is_ours(c)) {
            warn(
                "Delivery report was never sent — re-sending after restart",
                [
                    ("id", campaign.id.as_str().into()),
                    ("deliveredAt", campaign.updated_at.into()),
                ],
            );
            // A re-send carries the SAME opinion the report was built with.
            let reviewed = campaign
                .delivery
                .independent_review
                .as_ref()
                .is_some_and(|r| r.ok);
            let campaign = Owned::new(campaign);
            if !reviewed {
                self.call_gather_independent_review(&campaign).await?;
            }
            let report = self.call_build_delivery_report(&campaign, true).await?;
            if self.tell(&campaign, report).await {
                campaign.with(|c| c.delivery.delivery_reported = Some(true));
                self.persist(&campaign, false)?;
            }
        }
        // Self-revival appointments are timer-backed and die with the process.
        let waiting = self.storage.list_awaiting_auto_revive()?;
        for campaign in waiting.into_iter().filter(|c| self.is_ours(c)) {
            let stored = campaign.auto_revive_at.unwrap_or(0.0) - date_now();
            let registry = all_providers_cooling_down_ms(&self.health);
            let horizon = if registry > 0.0 {
                min2(Some(stored), Some(registry + 60_000.0))
            } else {
                min2(Some(stored), Some(0.0))
            };
            let due_in_ms = max2(horizon, Some(120_000.0)).unwrap_or_default();
            info(
                "Re-arming campaign self-revival after restart",
                [
                    ("id", campaign.id.as_str().into()),
                    ("dueInMs", due_in_ms.into()),
                    ("storedInMs", stored.into()),
                    ("registryInMs", registry.into()),
                ],
            );
            self.schedule_auto_revive(&campaign.id, due_in_ms, campaign.auto_revive_at);
        }
        Ok(())
    }

    async fn resume_one(&self, campaign: &CampaignCell) -> Result<(), Error> {
        match campaign.with(|c| c.state) {
            CampaignState::DraftingGdd | CampaignState::Executing => {
                self.resume_working(campaign).await
            }
            CampaignState::Planning => {
                // The ladder is persisted BEFORE the announcement that precedes the flip to
                // `executing`, so a restart may find planning + a complete ladder.
                let id = campaign.with(|c| c.id.clone());
                if self.is_idea_mode_before_approval(campaign) {
                    info(
                        "Campaign resuming the GDD approval gate instead of planning",
                        [("id", id.into())],
                    );
                    let (this, cell) = (self.rc(), campaign.clone());
                    return start(async move { this.reenter_approval_gate(&cell, None).await })
                        .await;
                }
                let (total, at, ready) = campaign.with(|c| {
                    (
                        c.milestones.len(),
                        c.current_milestone,
                        current_milestone(c).is_some(),
                    )
                });
                if total > 0 && ready {
                    info(
                        "Campaign resuming a persisted ladder instead of replanning",
                        [
                            ("id", id.into()),
                            ("milestones", (total as f64).into()),
                            ("currentMilestone", at.into()),
                        ],
                    );
                    return self.call_submit_current_milestone(campaign, None);
                }
                self.launch_detached(id);
                Ok(())
            }
            // Passive by design; only its expiry is re-armed.
            CampaignState::AwaitingApproval => {
                self.arm_approval_expiry(&campaign.with(|c| c.id.clone()))
            }
            _ => Ok(()),
        }
    }

    /// The `drafting-gdd` and `executing` arm of `resumeOne`.
    async fn resume_working(&self, campaign: &CampaignCell) -> Result<(), Error> {
        let drafting = campaign.with(|c| c.state) == CampaignState::DraftingGdd;
        // A STOP RECORDED BEFORE THE RESTART IS AN OUTCOME, judged before any tip.
        if !drafting {
            let (requested, task_id) = campaign.with(|c| {
                (
                    c.stop_requested_at.is_some(),
                    current_milestone(c).and_then(|m| m.evidence.task_id.clone()),
                )
            });
            if requested || task_id.is_some_and(|t| self.lineage_was_cancelled_on_purpose(&t)) {
                let (this, cell) = (self.rc(), campaign.clone());
                return start(async move { this.land_recorded_stop(&cell).await }).await;
            }
        }
        // …and a stopped DRAFT is an outcome too.
        if drafting
            && campaign
                .with(|c| c.draft_task_id.clone())
                .is_some_and(|t| self.lineage_was_cancelled_on_purpose(&t))
        {
            let (this, cell) = (self.rc(), campaign.clone());
            return start(async move { this.land_draft_stop(&cell).await }).await;
        }
        let root_task_id = campaign.with(|c| {
            if drafting {
                c.draft_task_id.clone()
            } else {
                current_milestone(c).and_then(|m| m.evidence.task_id.clone())
            }
        });
        // Follow the retry lineage, not the single id the campaign last saw.
        let task = match root_task_id.filter(|t| !t.is_empty()) {
            Some(root) => self.task_manager.find_latest_lineage_task(&root)?,
            None => None,
        };
        let (id, state, milestone) = campaign.with(|c| {
            (
                c.id.clone(),
                c.state,
                current_milestone(c).map(|m| m.spec.id.clone()),
            )
        });
        if let Some(task) = task {
            if task.status == TaskStatus::Paused {
                // A SPRINT is resubmitted, not replayed.
                if !drafting {
                    info(
                        "Campaign resubmitting the milestone instead of replaying a paused sprint",
                        [
                            ("id", id.into()),
                            (
                                "milestone",
                                milestone.map_or(sb_js::json::Value::Undefined, Into::into),
                            ),
                            ("pausedTask", task.id.into()),
                        ],
                    );
                    return self.call_submit_current_milestone(campaign, Some(false));
                }
                if let Some(resumed) = self.task_manager.resume_task(&task.id)? {
                    self.adopt_task(campaign, &resumed.id)?;
                    info(
                        "Campaign resumed paused task after restart",
                        [
                            ("id", id.into()),
                            ("pausedTask", task.id.into()),
                            ("resumedTask", resumed.id.into()),
                        ],
                    );
                    return Ok(());
                }
                // fall through to resubmission when resume was refused
            } else if ACTIVE_STATUSES.contains(&task.status) {
                return self.adopt_task(campaign, &task.id);
            } else if task.status == TaskStatus::Completed {
                // Landed while we were down. Judge it.
                let output = task.result.unwrap_or_default();
                if drafting {
                    return self
                        .call_on_draft_settled(campaign, task.status, output)
                        .await;
                }
                if let Some(milestone) = milestone {
                    return self
                        .call_on_milestone_outcome(campaign, milestone, task.status, output, false)
                        .await;
                }
            } else if state == CampaignState::Executing {
                // A terminal NON-completed tip found at boot is an outcome.
                if let Some(milestone) = milestone {
                    info(
                        "Campaign judging a terminal tip found at boot",
                        [
                            ("id", id.as_str().into()),
                            ("milestone", milestone.as_str().into()),
                            ("status", task.status.as_str().into()),
                        ],
                    );
                    let output = task.error.or(task.result).unwrap_or_default();
                    return self
                        .call_on_milestone_outcome(campaign, milestone, task.status, output, true)
                        .await;
                }
            }
        }
        // The process died mid-task; the settlement events will never come.
        info(
            "Campaign resuming after restart",
            [("id", id.into()), ("state", state.as_str().into())],
        );
        if drafting {
            self.submit_draft(campaign, None)
        } else {
            // A restart is not the milestone's fault — do not burn its budget.
            self.call_submit_current_milestone(campaign, Some(false))
        }
    }
}

fn truthy_number(n: f64) -> bool {
    n != 0.0 && !n.is_nan()
}

/// `new Date(t).toISOString()`.
fn iso(t: f64) -> Result<String, Error> {
    sb_js::date::to_iso_string(t).ok_or_else(|| {
        Error::Js(sb_js::jsre::JsError {
            kind: sb_js::jsre::ErrorKind::RangeError,
            message: "Invalid time value".to_owned(),
        })
    })
}

/// `trimStart()`.
fn trim_start(text: &[u16]) -> &[u16] {
    let trimmed = trim_units(text);
    if trimmed.is_empty() {
        return trimmed;
    }
    let at = index_of(text, trimmed, 0).unwrap_or(0);
    text.get(at..).unwrap_or_default()
}
