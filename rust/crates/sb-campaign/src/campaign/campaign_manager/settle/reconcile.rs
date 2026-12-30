//! What a settled task does to its campaign: the serialized settle chain, the draft path and
//! the milestone path up to the outcome.

use sb_acceptance::campaign::model::{CampaignState, MilestoneStatus};
use sb_contracts::AppError;
use sb_contracts::tasks::types::{ACTIVE_STATUSES, Task, TaskCancelReason, TaskStatus};
use sb_js::JsString;
use sb_providers::agents::providers::provider_outage::all_providers_cooling_down_ms;
use sb_rt::{Owned, date_now, set_timeout, sleep, start, yield_now};

use super::super::manager::{info, warn};
use super::super::transition::{current_milestone, joined};
use super::super::{CampaignCell, CampaignManager};
use super::classify::capability_gap_in;
use super::common::{head, milestone_of, set, tail};
use crate::Error;
use crate::campaign::campaign_budget_wait::{BudgetHold, hold_for_budget};
use crate::re::{Rx, js_regex};
use crate::units::{js, lossy};

js_regex!(NAMES_RETRY, r"Reaped:|Auto-retry \d+\/\d+", "i");
js_regex!(
    PROVIDER_WORDING,
    r"provider_unavailable|All providers (failed|are in cooldown)",
    "i"
);
js_regex!(PROMISED, r"Auto-retry \d+\/\d+ in ~(\d+)s", "");
js_regex!(DRAFT_OUTAGE, r"provider|cooldown|quota|rate.?limit", "i");

const DAY_MS: f64 = 24.0 * 60.0 * 60_000.0;

/// What a settle that names a pending retry of the executor is deferred by.
struct Deferral {
    promised_ms: f64,
    /// The promised horizon passed and the tip is still the same terminal task.
    promise_dead: bool,
    /// The 24 h bound of the deferral is spent.
    bound_spent: bool,
    defer_since: f64,
    wait_ms: f64,
}

impl CampaignManager {
    /// `None` when nothing in the output promises a retry.
    fn pending_retry(
        &self,
        output: &JsString,
        tip_updated_at: Option<f64>,
        deferred_since: Option<f64>,
    ) -> Result<Option<Deferral>, Error> {
        let units = output.units();
        let names_retry = NAMES_RETRY.test(units)?;
        // Provider wording alone is not a promise: it defers only while the chain cools.
        let provider_wording = PROVIDER_WORDING.test(units)?;
        if !(names_retry || (provider_wording && all_providers_cooling_down_ms(&self.health) > 0.0))
        {
            return Ok(None);
        }
        let promised = PROMISED.exec(units)?.and_then(|m| {
            m.group(units, 1)
                .map(|g| sb_js::number::to_number(&lossy(g)))
        });
        let promised_ms = promised.unwrap_or(600.0) * 1000.0;
        let defer_since = deferred_since.unwrap_or_else(date_now);
        let promise_dead =
            tip_updated_at.is_some_and(|at| date_now() > at + promised_ms + 5.0 * 60_000.0);
        let bound_spent = date_now() - defer_since >= DAY_MS;
        let wait_ms = sb_js::number::js_min(
            sb_js::number::js_max(promised_ms + 60_000.0, 60_000.0),
            12.0 * 60.0 * 60_000.0,
        );
        Ok(Some(Deferral {
            promised_ms,
            promise_dead,
            bound_spent,
            defer_since,
            wait_ms,
        }))
    }

    pub(crate) fn enqueue_settle(
        &self,
        campaign_id: &str,
        work: Box<dyn FnOnce() -> sb_contracts::LocalFuture<'static, Result<(), AppError>>>,
    ) {
        if self.disposed.get() {
            return;
        }
        let previous = self.settle_chains.borrow().get(campaign_id).cloned();
        let id = campaign_id.to_owned();
        let next = start(async move {
            match previous {
                Some(previous) => previous.await,
                // `Promise.resolve().then(fn)`
                None => yield_now().await,
            }
            if let Err(error) = work().await {
                warn(
                    "Campaign settlement handler failed",
                    [("id", id.into()), ("error", error.message.into())],
                );
            }
        });
        self.settle_chains
            .borrow_mut()
            .insert(campaign_id.to_owned(), next);
    }

    /// A settle of this manager's own timers: `enqueueSettle` after `delay_ms`.
    fn settle_after(
        &self,
        campaign_id: &str,
        delay_ms: f64,
        work: impl FnOnce() -> sb_contracts::LocalFuture<'static, Result<(), AppError>> + 'static,
    ) {
        let (this, id) = (self.rc(), campaign_id.to_owned());
        set_timeout(sb_js::timer_delay(delay_ms), move || {
            this.call_enqueue_settle(&id, Box::new(work));
        })
        .unref();
    }

    fn settle_draft_after(
        &self,
        campaign_id: &str,
        delay_ms: f64,
        status: TaskStatus,
        output: JsString,
    ) {
        let (this, id) = (self.rc(), campaign_id.to_owned());
        self.settle_after(campaign_id, delay_ms, move || {
            Box::pin(async move {
                this.reconcile_draft_after_settle(&id, status, output)
                    .await
                    .map_err(Error::into_app)
            })
        });
    }

    pub(crate) async fn handle_task_settled(
        &self,
        task_id: String,
        status: TaskStatus,
        output: JsString,
    ) -> Result<(), Error> {
        // Correlation is by task LINEAGE; handlers are serialized per campaign and
        // re-validate against fresh storage when they run.
        let active = self.storage.list_active()?;
        for campaign in active.iter().filter(|c| self.is_ours(c)) {
            if campaign.state == CampaignState::DraftingGdd
                && let Some(draft) = campaign.draft_task_id.as_deref().filter(|d| !d.is_empty())
                && self.task_manager.is_in_lineage(draft, &task_id)?
            {
                self.queue_draft_settle(&campaign.id, &task_id, status, output);
                return Ok(());
            }
            // A PERSON'S CANCELLATION reaches the campaign whichever of its lineages it
            // lands on.
            if campaign.state == CampaignState::Executing && status == TaskStatus::Cancelled {
                let cancelled_root = self.readable_lineage_root_of(&task_id);
                let mut owns_it = false;
                for m in &campaign.milestones {
                    let Some(own) = m.evidence.task_id.as_deref().filter(|t| !t.is_empty()) else {
                        continue;
                    };
                    if self.task_manager.is_in_lineage(own, &task_id)?
                        || self.task_manager.is_in_lineage(&task_id, own)?
                        || (cancelled_root.is_some()
                            && self.readable_lineage_root_of(own) == cancelled_root)
                        || m.evidence
                            .task_ids
                            .as_ref()
                            .is_some_and(|ids| ids.contains(&task_id))
                    {
                        owns_it = true;
                        break;
                    }
                }
                let row = self.task_manager.get_status(&task_id)?;
                if owns_it && row.and_then(|r| r.cancel_reason) == Some(TaskCancelReason::User) {
                    return self.stop_from_lineage(&campaign.id, task_id, cancelled_root);
                }
            }
            if campaign.state == CampaignState::Executing
                && let Some(own) = current_milestone(campaign)
                    .and_then(|m| m.evidence.task_id.as_deref())
                    .filter(|t| !t.is_empty())
                && self.task_manager.is_in_lineage(own, &task_id)?
            {
                self.queue_milestone_settle(&campaign.id, &task_id, status, output);
                return Ok(());
            }
        }
        Ok(())
    }

    fn queue_draft_settle(
        &self,
        campaign_id: &str,
        task_id: &str,
        status: TaskStatus,
        output: JsString,
    ) {
        let (this, id, task_id) = (self.rc(), campaign_id.to_owned(), task_id.to_owned());
        self.call_enqueue_settle(
            campaign_id,
            Box::new(move || {
                Box::pin(async move {
                    let still = async {
                        let Some(fresh) = this.storage.get(&id)? else {
                            return Ok(None);
                        };
                        if fresh.state != CampaignState::DraftingGdd {
                            return Ok(None);
                        }
                        let Some(draft) = fresh.draft_task_id.as_deref().filter(|d| !d.is_empty())
                        else {
                            return Ok(None);
                        };
                        if !this.task_manager.is_in_lineage(draft, &task_id)? {
                            return Ok::<_, Error>(None);
                        }
                        Ok(Some(Owned::new(fresh)))
                    };
                    // already handled or moved on
                    let Some(fresh) = still.await.map_err(Error::into_app)? else {
                        return Ok(());
                    };
                    this.call_on_draft_settled(&fresh, status, output)
                        .await
                        .map_err(Error::into_app)
                })
            }),
        );
    }

    /// The stop mark is stamped at once; the stop itself is carried out in turn.
    fn stop_from_lineage(
        &self,
        campaign_id: &str,
        task_id: String,
        cancelled_root: Option<String>,
    ) -> Result<(), Error> {
        // RECORDED NOW, not when the handler runs.
        let stopped = self.storage.get(campaign_id)?;
        let generation = stopped
            .as_ref()
            .and_then(|s| s.stop_generation)
            .unwrap_or(0.0);
        // …AND ONLY FOR THE WORK THE CAMPAIGN IS DOING NOW.
        let live = stopped
            .as_ref()
            .and_then(|s| current_milestone(s))
            .and_then(|m| m.evidence.task_id.clone());
        let live_root = live
            .as_deref()
            .filter(|t| !t.is_empty())
            .and_then(|t| self.readable_lineage_root_of(t));
        let about_current_work = live.as_deref() == Some(task_id.as_str())
            || live_root.is_none()
            || cancelled_root.is_none()
            || live_root == cancelled_root;
        if let Some(mut stopped) = stopped
            && stopped.stop_requested_at.is_none()
            && about_current_work
        {
            stopped.stop_requested_at = Some(date_now());
            self.persist(&Owned::new(stopped), false)?;
        }
        let (this, id) = (self.rc(), campaign_id.to_owned());
        self.call_enqueue_settle(
            campaign_id,
            Box::new(move || {
                Box::pin(async move {
                    this.land_queued_stop(&id, generation, task_id, cancelled_root)
                        .await
                        .map_err(Error::into_app)
                })
            }),
        );
        Ok(())
    }

    async fn land_queued_stop(
        &self,
        campaign_id: &str,
        generation: f64,
        task_id: String,
        cancelled_root: Option<String>,
    ) -> Result<(), Error> {
        let fresh = self.storage.get(campaign_id)?;
        // …and it belongs to the generation it was queued in.
        if let Some(fresh) = fresh.as_ref()
            && fresh.stop_generation.unwrap_or(0.0) != generation
        {
            info(
                "A queued stop belongs to an earlier generation of this campaign — ignored",
                [
                    ("id", campaign_id.into()),
                    ("queuedAt", generation.into()),
                    ("now", fresh.stop_generation.unwrap_or(0.0).into()),
                ],
            );
            return Ok(());
        }
        let Some(fresh) = fresh.filter(|f| f.state == CampaignState::Executing) else {
            return Ok(());
        };
        let Some(current) = current_milestone(&fresh).cloned() else {
            return Ok(());
        };
        // …and it must be about the work the campaign is doing NOW.
        let current_task = current.evidence.task_id.as_deref();
        let current_root = current_task
            .filter(|t| !t.is_empty())
            .and_then(|t| self.readable_lineage_root_of(t));
        if current_task != Some(task_id.as_str())
            && current_root.is_some()
            && cancelled_root.is_some()
            && current_root != cancelled_root
        {
            info(
                "A stop about earlier work does not stop the campaign's current sprint",
                [
                    ("id", campaign_id.into()),
                    ("cancelled", task_id.as_str().into()),
                    (
                        "current",
                        current_task.map_or(sb_js::json::Value::Undefined, Into::into),
                    ),
                ],
            );
            return Ok(());
        }
        let cell = Owned::new(fresh);
        self.land_cancelled_sprint(
            &cell,
            &current.spec.id,
            "Campaign stopped: one of its lineages was cancelled on purpose",
            ("taskId", task_id),
        )
        .await
    }

    /// The two inline copies of a carried-out stop: unlike `landRecordedStop` they fail a
    /// green sprint too and go on when the save is refused.
    async fn land_cancelled_sprint(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        message: &str,
        detail: (&str, String),
    ) -> Result<(), Error> {
        let title = self.mark_cancelled(campaign, milestone_id);
        self.persist(campaign, false)?;
        self.cancel_live_lineages(campaign, "a sprint of this campaign was cancelled", false)?;
        let id = campaign.with(|c| c.id.clone());
        info(message, [("id", id.into()), (detail.0, detail.1.into())]);
        let line = stopped_line(&title);
        self.tell(campaign, line).await;
        Ok(())
    }

    /// The sprint fails and the campaign lands `failed` with nothing owed.
    fn mark_cancelled(&self, campaign: &CampaignCell, milestone_id: &str) -> JsString {
        let title = set(campaign, milestone_id, &[], |m| {
            m.status = MilestoneStatus::Failed;
            m.spec.title.clone()
        })
        .unwrap_or_default();
        campaign.with(|c| {
            c.state = CampaignState::Failed;
            c.auto_revive_at = None;
            c.last_error = Some(joined(&[
                "NOT DELIVERED — ".into(),
                title.clone(),
                " was cancelled".into(),
            ]));
            c.delivery.delivery_reported = Some(true);
        });
        title
    }

    fn queue_milestone_settle(
        &self,
        campaign_id: &str,
        task_id: &str,
        status: TaskStatus,
        output: JsString,
    ) {
        let (this, id, task_id) = (self.rc(), campaign_id.to_owned(), task_id.to_owned());
        self.call_enqueue_settle(
            campaign_id,
            Box::new(move || {
                Box::pin(async move {
                    let still = || -> Result<Option<(CampaignCell, String)>, Error> {
                        let Some(fresh) = this.storage.get(&id)? else {
                            return Ok(None);
                        };
                        if fresh.state != CampaignState::Executing {
                            return Ok(None);
                        }
                        let Some(milestone) = current_milestone(&fresh) else {
                            return Ok(None);
                        };
                        let Some(own) = milestone
                            .evidence
                            .task_id
                            .as_deref()
                            .filter(|t| !t.is_empty())
                        else {
                            return Ok(None);
                        };
                        if !this.task_manager.is_in_lineage(own, &task_id)? {
                            return Ok(None);
                        }
                        let milestone_id = milestone.spec.id.clone();
                        Ok(Some((Owned::new(fresh), milestone_id)))
                    };
                    // the ladder already advanced past this settlement
                    let Some((fresh, milestone_id)) = still().map_err(Error::into_app)? else {
                        return Ok(());
                    };
                    let manager = this.clone();
                    start(async move {
                        manager
                            .on_milestone_settled(&fresh, &milestone_id, status, output)
                            .await
                    })
                    .await
                    .map_err(Error::into_app)
                })
            }),
        );
    }

    /// The executor commits the task's lease back after `complete()`: what reads the tree
    /// waits behind that write-back.
    async fn after_write_back(&self) {
        if self.completed_settle_delay_ms > 0.0 {
            sleep(sb_js::timer_delay(self.completed_settle_delay_ms)).await;
        }
    }

    pub(crate) async fn on_draft_settled(
        &self,
        campaign: &CampaignCell,
        status: TaskStatus,
        output: JsString,
    ) -> Result<(), Error> {
        if status == TaskStatus::Completed {
            self.after_write_back().await;
            let draft = campaign.with(|c| c.draft_task_id.clone());
            let gdd_path = self
                .drafted_gdd_path(draft.as_deref(), &output)?
                .filter(|p| !p.is_empty());
            let attempts = campaign.with(|c| c.draft_attempts);
            let Some(gdd_path) = gdd_path else {
                // The draft "completed" without the document: this round is charged.
                let gap = "no *GDD*.md was found under docs/ (searched recursively)";
                if attempts >= self.max_draft_attempts {
                    let error = JsString::from(
                        format!(
                            "GDD draft completed {} times but {gap}",
                            sb_js::number::number_to_string(attempts + 1.0)
                        )
                        .as_str(),
                    );
                    campaign.with(|c| {
                        c.state = CampaignState::Failed;
                        c.last_error = Some(error.clone());
                    });
                    self.persist(campaign, false)?;
                    let line = joined(&[
                        "GDD drafting failed — ".into(),
                        error,
                        ". Share the document, or reply **kampanya devam** to try again.".into(),
                    ]);
                    self.tell(campaign, line).await;
                    return Ok(());
                }
                campaign.with(|c| c.draft_attempts += 1.0);
                let note = JsString::from(
                    format!(
                        "The previous draft never wrote the GDD file under docs/ — {gap}. Write the file this time, as docs/<GameName>_GDD.md."
                    )
                    .as_str(),
                );
                return self.submit_draft(campaign, Some(&note));
            };
            let id = campaign.with(|c| {
                c.gdd_path = Some(gdd_path.clone());
                c.state = CampaignState::AwaitingApproval;
                c.id.clone()
            });
            if self.persist(campaign, false)? {
                self.arm_approval_expiry(&id)?;
            }
            let line = format!(
                "GDD drafted at `{gdd_path}`. Review it — reply **evet/onay** to start the build, or **revise: <what to change>** (revision {} of max {}).",
                sb_js::number::number_to_string(campaign.with(|c| c.draft_attempts) + 1.0),
                sb_js::number::number_to_string(self.max_draft_attempts)
            );
            self.tell(campaign, line.as_str().into()).await;
            return Ok(());
        }
        // A block or failure may be the executor parking the task for a retry: wait the
        // grace window and look at the lineage again, on the settle chain.
        let id = campaign.with(|c| c.id.clone());
        self.settle_draft_after(&id, self.retry_adoption_grace_ms, status, output);
        Ok(())
    }

    /// Draft-lineage counterpart of `reconcileMilestoneAfterSettle`.
    pub(crate) async fn reconcile_draft_after_settle(
        &self,
        campaign_id: &str,
        settled_status: TaskStatus,
        settled_output: JsString,
    ) -> Result<(), Error> {
        let Some(fresh) = self.storage.get(campaign_id)? else {
            return Ok(());
        };
        if fresh.state != CampaignState::DraftingGdd {
            return Ok(());
        }
        let Some(draft) = fresh.draft_task_id.clone().filter(|d| !d.is_empty()) else {
            return Ok(());
        };
        let campaign = Owned::new(fresh);
        // A STOP ORDER ANYWHERE IN THE DRAFT'S LINEAGE outranks every continuation.
        if self.lineage_was_cancelled_on_purpose(&draft) {
            let (this, cell) = (self.rc(), campaign.clone());
            return start(async move { this.land_draft_stop(&cell).await }).await;
        }
        let tip = self.task_manager.find_latest_lineage_task(&draft)?;
        if let Some(tip) = tip.as_ref() {
            if ACTIVE_STATUSES.contains(&tip.status) && tip.status != TaskStatus::Paused {
                self.adopt_task(&campaign, &tip.id)?;
                info(
                    "Campaign adopted executor retry of the GDD draft instead of redrafting",
                    [
                        ("id", campaign_id.into()),
                        ("adoptedTask", tip.id.as_str().into()),
                    ],
                );
                return Ok(());
            }
            if self.resume_paused(&campaign, tip)? {
                return Ok(());
            }
            if tip.status == TaskStatus::Completed {
                let output = tip.result.clone().unwrap_or_default();
                return self
                    .call_on_draft_settled(&campaign, TaskStatus::Completed, output)
                    .await;
            }
        }
        let newer = tip.as_ref().filter(|t| t.id != draft);
        let status = newer.map_or(settled_status, |t| t.status);
        let output = match newer {
            Some(t) => t
                .error
                .clone()
                .or_else(|| t.result.clone())
                .unwrap_or_default(),
            None => settled_output,
        };
        if self.hold_draft_for_budget(&campaign, &draft, status, &output)? {
            return Ok(());
        }
        // A reaped or auto-retry tip names a retry the executor WILL mint: wait one
        // promised horizon before judging.
        let tip_updated_at = tip.as_ref().map(|t| t.updated_at);
        let deferred_since = campaign.with(|c| c.draft_deferred_since);
        if let Some(retry) = self.pending_retry(&output, tip_updated_at, deferred_since)? {
            if retry.bound_spent {
                warn(
                    "GDD draft deferral passed its 24h bound — judging the outcome",
                    [
                        ("id", campaign_id.into()),
                        ("deferredForMs", (date_now() - retry.defer_since).into()),
                    ],
                );
            }
            if !retry.promise_dead && !retry.bound_spent {
                campaign.with(|c| c.draft_deferred_since = Some(retry.defer_since));
                self.persist(&campaign, false)?;
                info(
                    "Campaign deferring GDD draft judgement to the executor's pending retry",
                    [
                        ("id", campaign_id.into()),
                        ("recheckInMs", retry.wait_ms.into()),
                    ],
                );
                self.settle_draft_after(campaign_id, retry.wait_ms, status, output);
                return Ok(());
            }
        }
        campaign.with(|c| c.draft_deferred_since = None);

        // A measured full outage is a scheduled wait, not a draft failure.
        let outage_wait_ms = all_providers_cooling_down_ms(&self.health);
        if DRAFT_OUTAGE.test(output.units())? && outage_wait_ms > 0.0 {
            let delay_ms = sb_js::number::js_max(outage_wait_ms, 60_000.0) + 60_000.0;
            let error = joined(&[
                format!(
                    "GDD draft {} during a full provider outage: ",
                    status.as_str()
                )
                .into(),
                head(&output, 200),
            ]);
            let due = date_now() + delay_ms;
            campaign.with(|c| {
                c.state = CampaignState::Failed;
                c.last_error = Some(error);
                c.auto_revive_at = Some(due);
            });
            self.persist(&campaign, false)?;
            let due = campaign.with(|c| c.auto_revive_at);
            self.schedule_auto_revive(campaign_id, delay_ms, due);
            info(
                "GDD draft parked by a provider outage — no revision round charged",
                [("id", campaign_id.into()), ("reviveInMs", delay_ms.into())],
            );
            let cause =
                self.outage_cause(&campaign.with(|c| c.last_error.clone()).unwrap_or_default());
            let line = joined(&[
                "⏸️ Campaign paused by a provider outage while drafting the GDD.\nCause: ".into(),
                cause,
                format!(
                    "\nSelf-revival armed for {} (when the provider chain recovers). Reply **kampanya devam** to revive sooner.",
                    self.locale_time(due.unwrap_or(f64::NAN))
                )
                .into(),
            ]);
            self.tell(&campaign, line).await;
            return Ok(());
        }

        if campaign.with(|c| c.draft_attempts) >= self.max_draft_attempts {
            let error = joined(&[
                format!("GDD draft {}: ", status.as_str()).into(),
                head(&output, 200),
            ]);
            campaign.with(|c| {
                c.state = CampaignState::Failed;
                c.last_error = Some(error.clone());
            });
            self.persist(&campaign, false)?;
            let line = joined(&[
                format!(
                    "GDD drafting {} — campaign failed. Cause: ",
                    status.as_str()
                )
                .into(),
                error,
            ]);
            self.tell(&campaign, line).await;
            return Ok(());
        }
        // What is left is the draft's own failure, and that does spend a round.
        campaign.with(|c| c.draft_attempts += 1.0);
        let note = joined(&[
            format!("The previous draft attempt {}: ", status.as_str()).into(),
            head(&output, 400),
        ]);
        self.submit_draft(&campaign, Some(&note))
    }

    fn hold_draft_for_budget(
        &self,
        campaign: &CampaignCell,
        draft: &str,
        status: TaskStatus,
        output: &JsString,
    ) -> Result<bool, Error> {
        let mut failed: Option<Error> = None;
        let id = campaign.with(|c| c.id.clone());
        let held = hold_for_budget(
            BudgetHold {
                tasks: self.budget_tasks.clone(),
                task_id: Some(draft),
                milestone: None,
                status,
                output,
                recheck: &mut |wait_ms| {
                    self.settle_draft_after(&id, wait_ms, status, output.clone());
                },
                resubmit: &mut |parked| {
                    let done = (|| -> Result<(), Error> {
                        match self.task_manager.retry_task(&parked.id)? {
                            Some(again) => self.adopt_task(campaign, &again.id),
                            None => self.submit_draft(campaign, None),
                        }
                    })();
                    failed = done.err();
                },
            },
            date_now(),
        )?;
        match failed {
            Some(error) => Err(error),
            None => Ok(held),
        }
    }

    /// A paused tip that resumes is the current work again.
    fn resume_paused(&self, campaign: &CampaignCell, tip: &Task) -> Result<bool, Error> {
        if tip.status != TaskStatus::Paused {
            return Ok(false);
        }
        let Some(resumed) = self.task_manager.resume_task(&tip.id)? else {
            return Ok(false);
        };
        self.adopt_task(campaign, &resumed.id)?;
        Ok(true)
    }

    async fn on_milestone_settled(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        status: TaskStatus,
        output: JsString,
    ) -> Result<(), Error> {
        if status == TaskStatus::Completed {
            self.after_write_back().await;
            return self
                .call_on_milestone_outcome(campaign, milestone_id.to_owned(), status, output, true)
                .await;
        }
        // React after a grace window, against whatever the lineage says by then.
        let id = campaign.with(|c| c.id.clone());
        self.schedule_reconcile(
            &id,
            milestone_id,
            status,
            output,
            self.retry_adoption_grace_ms,
        );
        Ok(())
    }

    /// Reconcile runs INSIDE the per-campaign settle chain, never from a bare timer.
    pub(crate) fn schedule_reconcile(
        &self,
        campaign_id: &str,
        milestone_id: &str,
        status: TaskStatus,
        output: JsString,
        delay_ms: f64,
    ) {
        let (this, id, milestone) = (self.rc(), campaign_id.to_owned(), milestone_id.to_owned());
        self.settle_after(campaign_id, delay_ms, move || {
            Box::pin(async move {
                this.reconcile_milestone_after_settle(&id, &milestone, status, output)
                    .await
                    .map_err(Error::into_app)
            })
        });
    }

    /// Re-read the lineage and act on its CURRENT tip; only a lineage that ended badly costs
    /// the campaign an attempt.
    pub(crate) async fn reconcile_milestone_after_settle(
        &self,
        campaign_id: &str,
        milestone_id: &str,
        settled_status: TaskStatus,
        settled_output: JsString,
    ) -> Result<(), Error> {
        let Some(fresh) = self.storage.get(campaign_id)? else {
            return Ok(());
        };
        if fresh.state != CampaignState::Executing {
            return Ok(());
        }
        // ladder moved on
        let Some(milestone) = current_milestone(&fresh)
            .filter(|m| m.spec.id == milestone_id)
            .cloned()
        else {
            return Ok(());
        };
        let campaign = Owned::new(fresh);
        let task_id = milestone.evidence.task_id.clone().filter(|t| !t.is_empty());
        let tip = match task_id.as_deref() {
            Some(task_id) => self.task_manager.find_latest_lineage_task(task_id)?,
            None => None,
        };
        // A STOP ORDER ANYWHERE IN THE LINEAGE outranks every continuation.
        if task_id
            .as_deref()
            .is_some_and(|t| self.lineage_was_cancelled_on_purpose(t))
        {
            return self
                .land_cancelled_sprint(
                    &campaign,
                    milestone_id,
                    "Campaign stopped: a task in its lineage was cancelled on purpose",
                    ("milestone", milestone_id.to_owned()),
                )
                .await;
        }
        if let Some(tip) = tip.as_ref() {
            if ACTIVE_STATUSES.contains(&tip.status) && tip.status != TaskStatus::Paused {
                // The box binds the adoption path too.
                if self.start_time_box(&campaign, milestone_id).await? {
                    return Ok(());
                }
                self.adopt_task(&campaign, &tip.id)?;
                info(
                    "Campaign adopted executor retry instead of resubmitting",
                    [
                        ("id", campaign_id.into()),
                        ("milestone", milestone_id.into()),
                        ("adoptedTask", tip.id.as_str().into()),
                    ],
                );
                return Ok(());
            }
            if self.resume_paused(&campaign, tip)? {
                return Ok(());
            }
            if tip.status == TaskStatus::Completed {
                let output = tip.result.clone().unwrap_or_default();
                return self
                    .call_on_milestone_outcome(
                        &campaign,
                        milestone_id.to_owned(),
                        tip.status,
                        output,
                        true,
                    )
                    .await;
            }
        }
        let newer = tip
            .as_ref()
            .filter(|t| Some(t.id.as_str()) != milestone.evidence.task_id.as_deref());
        let status = newer.map_or(settled_status, |t| t.status);
        let output = match newer {
            Some(t) => t
                .error
                .clone()
                .or_else(|| t.result.clone())
                .unwrap_or_default(),
            None => settled_output,
        };
        // THE GAP, AT THE DOOR: captured once, from the full output, before any branch.
        if let Some(gap) = capability_gap_in(&output)? {
            set(&campaign, milestone_id, &["capabilityGap"], |m| {
                m.evidence.capability_gap = Some(gap);
            });
        }
        // A DELIBERATE CANCELLATION IS A STOP ORDER, read before the retry, time-box and
        // gap-advance branches; the reason comes from the SAME task as the status.
        let status_source = match (newer, task_id.as_deref()) {
            (Some(tip), _) => Some(tip.clone()),
            (None, Some(task_id)) => self.task_manager.get_status(task_id)?,
            (None, None) => None,
        };
        // A PERSON's stop, not any cancellation.
        if status == TaskStatus::Cancelled
            && status_source.and_then(|t| t.cancel_reason) == Some(TaskCancelReason::User)
        {
            let excerpt = tail(&output, 500);
            // THIS RUN'S gap, out of the full output.
            let gap = capability_gap_in(&output)?;
            set(
                &campaign,
                milestone_id,
                &["resultExcerpt", "capabilityGap"],
                |m| {
                    m.evidence.result_excerpt = Some(excerpt);
                    m.evidence.capability_gap = gap;
                },
            );
            let title = self.mark_cancelled(&campaign, milestone_id);
            self.persist(&campaign, false)?;
            let cancelled = tip
                .as_ref()
                .map(|t| t.id.clone())
                .or_else(|| milestone.evidence.task_id.clone());
            info(
                "Campaign stopped: its sprint was cancelled on purpose",
                [
                    ("id", campaign_id.into()),
                    ("milestone", milestone_id.into()),
                    (
                        "taskId",
                        cancelled.map_or(sb_js::json::Value::Undefined, Into::into),
                    ),
                ],
            );
            self.tell(&campaign, stopped_line(&title)).await;
            return Ok(());
        }
        // Deferral is TIME-bounded, not one-shot.
        let tip_updated_at = tip.as_ref().map(|t| t.updated_at);
        let deferred_since =
            milestone_of(&campaign, milestone_id).and_then(|m| m.budgets.reconcile_deferred_since);
        if let Some(retry) = self.pending_retry(&output, tip_updated_at, deferred_since)? {
            // TRUST BUT VERIFY THE PROMISE.
            if retry.promise_dead {
                warn(
                    "Deferred retry never arrived — judging the milestone outcome",
                    [
                        ("id", campaign_id.into()),
                        ("milestone", milestone_id.into()),
                        ("promisedMs", retry.promised_ms.into()),
                    ],
                );
            } else if !retry.bound_spent {
                set(&campaign, milestone_id, &["reconcileDeferredSince"], |m| {
                    m.budgets.reconcile_deferred_since = Some(retry.defer_since);
                });
                self.persist(&campaign, false)?;
                info(
                    "Campaign deferring to the executor's pending keep-alive retry",
                    [
                        ("id", campaign_id.into()),
                        ("milestone", milestone_id.into()),
                        ("recheckInMs", retry.wait_ms.into()),
                    ],
                );
                self.schedule_reconcile(campaign_id, milestone_id, status, output, retry.wait_ms);
                return Ok(());
            }
        }
        set(&campaign, milestone_id, &["reconcileDeferredSince"], |m| {
            m.budgets.reconcile_deferred_since = None;
        });
        self.call_on_milestone_outcome(&campaign, milestone_id.to_owned(), status, output, true)
            .await
    }

    /// Was this settle a PERSON's stop?
    pub(crate) fn stop_was_deliberate(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        status: TaskStatus,
    ) -> bool {
        if status != TaskStatus::Cancelled {
            return false;
        }
        let task_id = milestone_of(campaign, milestone_id).and_then(|m| m.evidence.task_id);
        let Some(task_id) = task_id.filter(|t| !t.is_empty()) else {
            return false;
        };
        if self.lineage_was_cancelled_on_purpose(&task_id) {
            return true;
        }
        matches!(
            self.task_manager.get_status(&task_id),
            Ok(Some(row)) if row.cancel_reason == Some(TaskCancelReason::User)
        )
    }
}

fn stopped_line(title: &JsString) -> JsString {
    joined(&[
        js("🛑 **".encode_utf16().collect()),
        title.clone(),
        "** was cancelled, so the campaign stops here. Reply **kampanya devam** to start it again."
            .into(),
    ])
}
