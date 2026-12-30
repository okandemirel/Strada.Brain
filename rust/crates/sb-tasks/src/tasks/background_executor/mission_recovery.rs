//! What brings a stopped mission back: the re-arm after a restart, the keep-alive and its
//! wake, and the resume or replan of a blocked goal.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use hashlink::LinkedHashMap;
use sb_contracts::AppError;
use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_js::JsString;
use sb_js::jsre::{self, RegExp};
use sb_js::number::{js_max, js_min, number_to_string as num};
use sb_log::logger::{Level, MetaValue};
use sb_providers::agents::providers::provider_outage::all_providers_cooling_down_ms;
use sb_rt::{Thrown, uncaught};

use super::lineage::{CARRY_RE, MARKER_RE, counted};
use super::log;
use super::scheduler::BackgroundExecutor;
use super::supervision::awaits_a_person;
use crate::tasks::auto_resume::{
    AutoResumeAction, AutoResumeState, GoalResumeKind, GoalResumeNext, MAX_MISSION_RETRIES,
    MissionAction, MissionKeepAliveDecision, decide_auto_resume, decide_mission_keep_alive,
    mission_retry_backoff_ms, strip_retry_machinery, submit_promised_resume, with_goal_resume,
};
use crate::tasks::budget_wait::BUDGET_WAIT_MARKER;
use crate::tasks::pending_question::{QUESTION_CODE_RE, question_notice_for};

/// Longest a keep-alive trusts one outage horizon before it measures again.
pub(super) const COOLDOWN_REPOLL_MS: f64 = 15.0 * 60_000.0;

pub(super) struct MissionState {
    /// Automatic resumes spent per lineage, with the progress each round reached.
    pub auto_resume_state: RefCell<HashMap<String, AutoResumeState>>,
    /// Mission retries spent per lineage.
    pub mission_retries: RefCell<LinkedHashMap<String, f64>>,
    /// Tasks whose keep-alive this process armed; `None` once the boot sweep read it.
    pub keep_alive_armed_here: RefCell<Option<HashSet<String>>>,
    /// Tasks a reaper aborted, whose terminal the reaper already wrote.
    pub reaped_inflight: RefCell<HashSet<String>>,
    /// Set when the last keep-alive call escalated: it wrote the task's outcome itself.
    pub keep_alive_escalated: Cell<bool>,
}

impl Default for MissionState {
    fn default() -> Self {
        Self {
            auto_resume_state: RefCell::default(),
            mission_retries: RefCell::default(),
            keep_alive_armed_here: RefCell::new(Some(HashSet::new())),
            reaped_inflight: RefCell::default(),
            keep_alive_escalated: Cell::new(false),
        }
    }
}

/// What a keep-alive call is told about itself.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct KeepAlive {
    /// `false` for a restart, which is not a failure.
    pub spend_attempt: Option<bool>,
    /// The caller measured the wallet as closed to this run.
    pub budget_wait: bool,
}

const RESTART: KeepAlive = KeepAlive {
    spend_attempt: Some(false),
    budget_wait: false,
};

const STAGGER_MS: f64 = 45_000.0;

fn matches(source: &str, flags: &str, text: &JsString) -> bool {
    RegExp::from_str(source, flags).is_ok_and(|mut re| re.test(text.units()))
}

fn replaced(text: &JsString, source: &str, flags: &str, with: &str) -> JsString {
    let with: Vec<u16> = with.encode_utf16().collect();
    match RegExp::from_str(source, flags) {
        Ok(mut re) => JsString::from_units(jsre::replace(text.units(), &mut re, &with)),
        Err(_) => text.clone(),
    }
}

fn head(text: &JsString, max: i64) -> JsString {
    text.slice(0, Some(max))
}

fn cat(parts: &[&str]) -> JsString {
    JsString::from(parts.concat().as_str())
}

fn joined(parts: &[&JsString]) -> JsString {
    JsString::from_units(
        parts
            .iter()
            .flat_map(|p| p.units().iter().copied())
            .collect(),
    )
}

fn is_live(status: TaskStatus) -> bool {
    matches!(
        status,
        TaskStatus::Pending | TaskStatus::Planning | TaskStatus::Executing
    )
}

impl BackgroundExecutor {
    /// Re-arm the keep-alives that died with the previous process, 90 s after boot so that
    /// startup recovery claims its tasks first.
    pub(super) fn schedule_keep_alive_rearm(&self) {
        self.schedule(
            90_000.0,
            None,
            Box::new(|me| {
                // Best-effort: a failure here must not affect boot.
                let _ = me.rearm_after_restart();
            }),
        );
    }

    fn rearm_after_restart(&self) -> Result<(), AppError> {
        let manager = self.manager();
        let mut candidates = match &manager {
            Some(manager) => manager.list_recoverable_tasks(50.0)?,
            None => Vec::new(),
        };
        // The sweep runs once; nothing reads the record after it.
        let armed_here = self
            .mission
            .keep_alive_armed_here
            .borrow_mut()
            .take()
            .unwrap_or_default();
        let mut seen_lineages = HashSet::new();
        let mut seen_prompt_roots: HashSet<Vec<u16>> = HashSet::new();
        candidates.sort_by(|a, b| {
            b.updated_at
                .partial_cmp(&a.updated_at)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let mut rearm_index = 0.0;
        for task in &candidates {
            if task.status != TaskStatus::Blocked || task.origin != Some(TaskOrigin::User) {
                continue;
            }
            let result = task.result.clone().unwrap_or_default();
            let marker = counted(&result, MARKER_RE);
            // An escalated mission or one on a question waits for a person; a budget wait is a
            // window that drains.
            let budget_wait = result.index_of(&BUDGET_WAIT_MARKER.into(), 0).is_some();
            let budget_still = match self.wallet.borrow().clone() {
                Some(wallet) => wallet.is_global_exceeded(None)?,
                None => false,
            };
            let id = ("taskId", MetaValue::from(task.id.as_str()));
            if budget_wait && !budget_still {
                log::safe(
                    Level::Info,
                    "Re-arming a mission that stopped on the BUDGET — the window has drained",
                    std::slice::from_ref(&id),
                );
            } else if awaits_a_person(&result) {
                log::safe(
                    Level::Info,
                    "Keep-alive re-arm skipped — mission already escalated to a person",
                    &[id],
                );
                continue;
            }
            // A goal tree a later attempt completed has nothing to resume.
            let goal = task.goal_root_id.as_deref().filter(|g| !g.is_empty());
            let tree_status = match (goal, &self.goal_storage) {
                (Some(goal), Some(storage)) => storage
                    .get_tree_status(goal)
                    .map_err(|e| AppError::new(e.to_string()))?,
                _ => None,
            };
            if tree_status.is_some_and(|s| s.to_string_lossy() == "completed") {
                log::safe(
                    Level::Info,
                    "Keep-alive re-arm skipped — its goal tree is already completed",
                    &[id, ("goalRootId", goal.unwrap_or_default().into())],
                );
                continue;
            }
            if armed_here.contains(&task.id) {
                log::safe(
                    Level::Info,
                    "Keep-alive re-arm skipped — this process already armed it",
                    &[id],
                );
                continue;
            }
            // The newest attempt of the lineage decides it.
            if let Some(tip) = self
                .lineage_tip_of(task)
                .filter(|tip| !tip.id.is_empty() && tip.id != task.id)
            {
                log::safe(
                    Level::Info,
                    "Keep-alive re-arm skipped — a later attempt in its lineage decides it",
                    &[
                        id,
                        ("laterTaskId", tip.id.as_str().into()),
                        ("laterStatus", tip.status.as_str().into()),
                    ],
                );
                continue;
            }
            // The explicit carry of a previous restart, and the counts of the whole lineage.
            let carried = counted(&result, CARRY_RE);
            let persisted = js_max(
                carried.or(marker).unwrap_or(0.0),
                self.retry_count_from_lineage(task)?,
            );
            let rearm_reason = if marker.is_some() {
                JsString::from("keep-alive re-armed after restart")
            } else {
                joined(&[
                    &"keep-alive re-armed after restart — ".into(),
                    &head(&result, 120),
                ])
            };
            let lineage = self.lineage_root_task_id(task)?;
            if !seen_lineages.insert(lineage.clone()) {
                continue;
            }
            let root = match &manager {
                Some(manager) => manager.get_status(&lineage)?,
                None => None,
            };
            let prompt_root = Self::mission_identity(task, root.as_ref().map(|r| &r.prompt));
            // One per mission, not one per chat: two missions of one chat are two missions.
            if !seen_prompt_roots.insert(prompt_root.units().to_vec()) {
                log::safe(
                    Level::Info,
                    "Keep-alive re-arm skipped — same mission already re-armed under a newer lineage",
                    &[id],
                );
                continue;
            }
            let stagger_ms = rearm_index * STAGGER_MS;
            log::safe(
                Level::Info,
                "Re-arming keep-alive orphaned by restart",
                &[
                    id,
                    ("lineageRoot", lineage.as_str().into()),
                    ("staggerMs", stagger_ms.into()),
                ],
            );
            rearm_index += 1.0;
            // The count goes on where the previous process left it.
            let key = format!("mission:{lineage}");
            let spent = self
                .mission
                .mission_retries
                .borrow()
                .get(&key)
                .copied()
                .unwrap_or(0.0);
            self.mission
                .mission_retries
                .borrow_mut()
                .insert(key, js_max(spent, persisted));
            if stagger_ms == 0.0 {
                self.schedule_mission_keep_alive(task, &rearm_reason, Some(RESTART))?;
            } else {
                let task = task.clone();
                let mission = task.id.clone();
                self.schedule(
                    stagger_ms,
                    Some(mission),
                    Box::new(move |me| {
                        if !me.wake_is_stale(&task) {
                            report_uncaught(me.schedule_mission_keep_alive(
                                &task,
                                &rearm_reason,
                                Some(RESTART),
                            ));
                        }
                    }),
                );
            }
        }
        // Tasks the restart itself parked.
        let paused = match &manager {
            Some(manager) => manager.list_paused_by_restart(50.0)?,
            None => Vec::new(),
        };
        for task in paused {
            let lineage = self.lineage_root_task_id(&task)?;
            if seen_lineages.contains(&lineage) {
                continue;
            }
            let root = match &manager {
                Some(manager) => manager.get_status(&lineage)?,
                None => None,
            };
            let prompt_root = Self::mission_identity(&task, root.as_ref().map(|r| &r.prompt));
            if seen_prompt_roots.contains(prompt_root.units()) {
                continue;
            }
            seen_lineages.insert(lineage);
            seen_prompt_roots.insert(prompt_root.units().to_vec());
            let stagger_ms = rearm_index * STAGGER_MS;
            rearm_index += 1.0;
            if stagger_ms == 0.0 {
                self.resume_paused(&task, &prompt_root);
            } else {
                self.schedule(
                    stagger_ms,
                    None,
                    Box::new(move |me| me.resume_paused(&task, &prompt_root)),
                );
            }
        }
        Ok(())
    }

    fn resume_paused(&self, task: &Task, prompt_root: &JsString) {
        if let Err(error) = self.try_resume_paused(task, prompt_root) {
            log::safe(
                Level::Warn,
                "Restart-paused task resume threw",
                &[
                    ("taskId", task.id.as_str().into()),
                    ("error", error.message.into()),
                ],
            );
        }
    }

    fn try_resume_paused(&self, task: &Task, prompt_root: &JsString) -> Result<(), AppError> {
        let id = ("taskId", MetaValue::from(task.id.as_str()));
        if self.is_lineage_cancelled(task) {
            log::safe(
                Level::Info,
                "Restart-paused task left alone — its lineage was cancelled",
                &[id],
            );
            return Ok(());
        }
        let manager = self.manager();
        let listed = match &manager {
            Some(manager) => manager.list_tasks(&task.chat_id, 10.0)?,
            None => Vec::new(),
        };
        let mut continued = false;
        for other in &listed {
            if other.id == task.id || !is_live(other.status) {
                continue;
            }
            let root = match &manager {
                Some(manager) => manager.get_status(&self.lineage_root_task_id(other)?)?,
                None => None,
            };
            if Self::mission_identity(other, root.as_ref().map(|r| &r.prompt)) == *prompt_root {
                continued = true;
                break;
            }
        }
        if continued {
            log::safe(
                Level::Info,
                "Restart-paused task left alone — the mission already continues under another task",
                &[id],
            );
            return Ok(());
        }
        let resumed = match &manager {
            Some(manager) => manager.resume_task(&task.id)?,
            None => None,
        };
        let message = if resumed.is_some() {
            "Resumed a task the restart had paused"
        } else {
            "Restart-paused task could not be resumed — a newer task in its lineage is live or done"
        };
        match resumed {
            Some(resumed) => log::safe(
                Level::Info,
                message,
                &[id, ("resumedAs", resumed.id.into())],
            ),
            None => log::safe(Level::Info, message, &[id]),
        }
        Ok(())
    }

    pub(super) fn all_providers_cooling_down_ms(&self) -> f64 {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(stub) = self.stubs.get().all_providers_cooling_down_ms {
            return stub();
        }
        all_providers_cooling_down_ms(&self.provider_health)
    }

    /// A failed run of a person's mission is submitted again on a backoff until it succeeds,
    /// the budget runs out or the cap is hit. True when a retry was scheduled: the caller must
    /// not fail the task as well.
    pub(super) fn schedule_mission_keep_alive(
        &self,
        task: &Task,
        reason: &JsString,
        options: Option<KeepAlive>,
    ) -> Result<bool, AppError> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(replaced) = self.stubs.get().mission_keep_alive {
            return Ok(replaced(reason));
        }
        self.mission.keep_alive_escalated.set(false);
        let Some(manager) = self.manager() else {
            return Ok(false);
        };
        if task.origin != Some(TaskOrigin::User) {
            return Ok(false);
        }
        let options = options.unwrap_or_default();
        let spend_attempt = options.spend_attempt != Some(false);
        // A question waits for its answer: it is delivered, not resubmitted.
        if matches("ask_user", "i", reason) {
            let message = question_notice_for(
                task.campaign_id.as_deref(),
                matches("gate|repeated|health", "i", reason),
            );
            // Visibility is best-effort.
            let _ = manager.append_task_notice(&task.id, &message.into());
            return Ok(false);
        }
        // Keyed on the lineage's root, which is stable across rounds.
        let key = format!("mission:{}", self.lineage_root_task_id(task)?);
        let attempt = self
            .mission
            .mission_retries
            .borrow()
            .get(&key)
            .copied()
            .unwrap_or(0.0);
        // A budget that cannot be read counts as spent.
        let exceeded = if options.budget_wait {
            Ok(true)
        } else {
            let reservation = self.run_reservations.borrow().get(&task.id).cloned();
            match self.wallet.borrow().clone() {
                Some(wallet) => wallet.is_global_exceeded(reservation.as_deref()),
                None => Ok(false),
            }
        };
        let budget_exceeded = exceeded.unwrap_or_else(|error| {
            log::safe(
                Level::Warn,
                "Budget could not be read while parking a mission — treating it as exceeded",
                &[
                    ("taskId", task.id.as_str().into()),
                    ("error", error.message.into()),
                ],
            );
            true
        });
        let mut decision = decide_mission_keep_alive(attempt, budget_exceeded);
        // A restart is not a failure, so it cannot be what gives up.
        if decision.action == MissionAction::Report && !spend_attempt && !budget_exceeded {
            decision = MissionKeepAliveDecision {
                action: MissionAction::Retry,
                attempt,
                backoff_ms: mission_retry_backoff_ms(attempt),
                report_reason: None,
            };
        }

        if decision.action == MissionAction::Report {
            self.mission.keep_alive_escalated.set(true);
            self.mission.mission_retries.borrow_mut().remove(&key);
            let mut notice = joined(&[
                &cat(&[
                    "MISSION STOPPED — needs you. ",
                    decision.report_reason.as_deref().unwrap_or("undefined"),
                    " Last blocker: ",
                ]),
                &head(reason, 200),
            ]);
            // A budget stop is a wait, and the next boot has to tell it from one that needs a
            // person.
            if budget_exceeded {
                notice.push_str(&format!(" {BUDGET_WAIT_MARKER}"));
            }
            let _ = manager.append_task_notice(&task.id, &notice);
            // The window drains: the row says it waits, and it is checked hourly.
            if budget_exceeded {
                let parked = joined(&[
                    &cat(&[
                        "Mission parked on the budget window. ",
                        BUDGET_WAIT_MARKER,
                        " Last blocker: ",
                    ]),
                    &head(reason, 160),
                ]);
                let _ = manager.block(&task.id, &parked);
                self.remember_armed(&task.id);
                let task = task.clone();
                let mission = task.id.clone();
                let reason = reason.clone();
                self.schedule(
                    60.0 * 60_000.0,
                    Some(mission),
                    Box::new(move |me| me.recheck_budget(&task, &reason)),
                );
                return Ok(true);
            }
            return Ok(false);
        }

        let spent = if spend_attempt {
            decision.attempt + 1.0
        } else {
            decision.attempt
        };
        self.mission
            .mission_retries
            .borrow_mut()
            .insert(key.clone(), spent);
        // A retry into an all-provider cooldown is a certain burn; but the horizon is not
        // trusted for longer than one re-poll.
        let cooldown_wait_ms = self.all_providers_cooling_down_ms();
        let capped = cooldown_wait_ms > COOLDOWN_REPOLL_MS;
        let backoff_ms = js_max(
            decision.backoff_ms,
            js_min(cooldown_wait_ms, COOLDOWN_REPOLL_MS),
        );
        // The block text is where the count survives a process death.
        let shown = js_min(decision.attempt + 1.0, MAX_MISSION_RETRIES);
        let short = head(reason, 160);
        let stripped = strip_retry_machinery(&short);
        let said = replaced(
            if stripped.is_empty() {
                &short
            } else {
                &stripped
            },
            r"failure retries still at \d+\/\d+",
            "gi",
            "failure retries (redacted)",
        );
        let carry = if spend_attempt {
            String::new()
        } else {
            format!(
                " Restart re-arm — failure retries still at {}/{}.",
                num(decision.attempt),
                num(MAX_MISSION_RETRIES)
            )
        };
        let text = joined(&[
            &"Transient failure — ".into(),
            &said,
            &format!(
                ". Auto-retry {}/{} in ~{}s.{carry}",
                num(shown),
                num(MAX_MISSION_RETRIES),
                num(sb_js::number::round(backoff_ms / 1000.0))
            )
            .as_str()
            .into(),
        ]);
        // Marking the block is cosmetic here.
        let _ = manager.block(&task.id, &text);
        self.remember_armed(&task.id);
        {
            let task = task.clone();
            let mission = task.id.clone();
            let reason = reason.clone();
            let wake = Wake {
                key,
                attempt: decision.attempt,
                capped,
                spend_attempt,
            };
            self.schedule(
                backoff_ms,
                Some(mission),
                Box::new(move |me| report_uncaught(me.wake_mission(&task, &reason, &wake))),
            );
        }
        let mut fields = vec![
            ("taskId", MetaValue::from(task.id.as_str())),
            ("attempt", (decision.attempt + 1.0).into()),
            ("backoffMs", backoff_ms.into()),
            ("reason", head(reason, 120).into()),
        ];
        if cooldown_wait_ms > 0.0 {
            fields.push(("waitingOutProviderCooldownMs", cooldown_wait_ms.into()));
        }
        log::safe(Level::Info, "Mission keep-alive scheduled", &fields);
        Ok(true)
    }

    fn remember_armed(&self, task_id: &str) {
        if let Some(armed) = self.mission.keep_alive_armed_here.borrow_mut().as_mut() {
            armed.insert(task_id.to_owned());
        }
    }

    /// The hourly re-check of a mission the budget stopped. Nothing on this path ends without
    /// another appointment.
    fn recheck_budget(&self, task: &Task, reason: &JsString) {
        if let Err(error) = self.try_recheck_budget(task, reason) {
            log::safe(
                Level::Warn,
                "Budget re-arm threw — parking the mission again",
                &[
                    ("taskId", task.id.as_str().into()),
                    ("error", error.message.into()),
                ],
            );
            let _ = self.schedule_mission_keep_alive(task, reason, None);
        }
    }

    fn try_recheck_budget(&self, task: &Task, reason: &JsString) -> Result<(), AppError> {
        if self.wake_is_stale(task) {
            return Ok(());
        }
        let id = ("taskId", MetaValue::from(task.id.as_str()));
        let walled = self.budget_still_walls(task).unwrap_or_else(|error| {
            log::safe(
                Level::Warn,
                "Budget re-arm could not read the budget — parking the mission again",
                &[id.clone(), ("error", error.message.into())],
            );
            true
        });
        if walled {
            let wait = KeepAlive {
                spend_attempt: None,
                budget_wait: true,
            };
            self.schedule_mission_keep_alive(task, reason, Some(wait))?;
            return Ok(());
        }
        log::safe(
            Level::Info,
            "Budget window drained — resuming stopped mission",
            std::slice::from_ref(&id),
        );
        // A resubmission that returns nothing, or throws, is not a resumption.
        let resumed = match self.manager() {
            Some(manager) => manager.retry_task(&task.id).unwrap_or_else(|error| {
                log::safe(
                    Level::Warn,
                    "Budget re-arm could not resubmit — parking the mission again",
                    &[id, ("error", error.message.into())],
                );
                None
            }),
            None => None,
        };
        if resumed.is_none() {
            self.schedule_mission_keep_alive(task, reason, None)?;
        }
        Ok(())
    }

    /// The first 160 units of the prompt at the root of a task's lineage.
    fn root_prompt_of(&self, task: &Task) -> JsString {
        let root = || -> Result<Option<Task>, AppError> {
            let Some(manager) = self.manager() else {
                return Ok(None);
            };
            let root_id = match manager.find_lineage_root_id(&task.id) {
                Some(found) => found?,
                None => None,
            };
            match root_id.filter(|id| !id.is_empty() && *id != task.id) {
                Some(id) => manager.get_status(&id),
                None => Ok(None),
            }
        };
        match root() {
            Ok(Some(root)) => head(&root.prompt, 160),
            _ => head(&task.prompt, 160),
        }
    }

    fn wake_mission(&self, task: &Task, reason: &JsString, wake: &Wake) -> Result<(), AppError> {
        // A deliberate stop outranks a keep-alive, and is judged before anything re-parks.
        if self.is_lineage_cancelled(task) {
            self.mission.mission_retries.borrow_mut().remove(&wake.key);
        }
        if self.wake_is_stale(task) {
            return Ok(());
        }
        let id = ("taskId", MetaValue::from(task.id.as_str()));
        // Still cooling at the re-poll: this wake was a measurement, not an attempt.
        if wake.capped && self.all_providers_cooling_down_ms() > 0.0 {
            self.mission
                .mission_retries
                .borrow_mut()
                .insert(wake.key.clone(), wake.attempt);
            log::safe(
                Level::Info,
                "Mission keep-alive re-polled the outage — still cooling, parking again without spending an attempt",
                &[
                    id.clone(),
                    ("attempt", wake.attempt.into()),
                    ("remainingMs", self.all_providers_cooling_down_ms().into()),
                ],
            );
            let again = KeepAlive {
                spend_attempt: Some(wake.spend_attempt),
                budget_wait: false,
            };
            // Status unreadable: fall through to the ordinary guards.
            if self
                .schedule_mission_keep_alive(task, reason, Some(again))
                .is_ok()
            {
                return Ok(());
            }
        }
        // Somebody else may have resubmitted the mission while the backoff ran.
        let prompt_root = self.root_prompt_of(task);
        let listed = match self.manager() {
            Some(manager) => manager.list_tasks(&task.chat_id, 10.0)?,
            None => Vec::new(),
        };
        let continued = listed.iter().any(|other| {
            other.id != task.id
                && is_live(other.status)
                && self.root_prompt_of(other) == prompt_root
        });
        let spent = self
            .mission
            .mission_retries
            .borrow()
            .get(&wake.key)
            .copied();
        if continued {
            // The count stays: a continuation is the mission continuing.
            log::safe(
                Level::Info,
                "Mission keep-alive retry skipped — the mission was already resubmitted elsewhere",
                &[id, ("attemptsSpent", spent.unwrap_or(0.0).into())],
            );
            return Ok(());
        }
        let retried = self
            .manager()
            .and_then(|manager| manager.retry_task(&task.id).ok().flatten());
        if retried.is_none() {
            // A resubmission that cannot happen is a failure of this attempt: it persists and
            // can end.
            log::safe(
                Level::Warn,
                "Mission keep-alive could not resubmit — charging the attempt and re-arming",
                &[
                    id,
                    (
                        "attemptsSpent",
                        self.mission
                            .mission_retries
                            .borrow()
                            .get(&wake.key)
                            .copied()
                            .unwrap_or(wake.attempt)
                            .into(),
                    ),
                ],
            );
            let text = joined(&[
                &"could not resubmit after backoff — ".into(),
                &head(reason, 150),
            ]);
            self.schedule_mission_keep_alive(task, &text, None)?;
        }
        Ok(())
    }

    /// Pick a partly finished goal tree back up instead of leaving it blocked.
    pub(super) fn auto_resume_blocked_goal(
        &self,
        task: &Task,
        root_id: Option<&str>,
        succeeded: f64,
        node_outcomes: &[JsString],
        stopped: &JsString,
    ) -> Result<(), AppError> {
        let (Some(root_id), Some(manager)) = (root_id.filter(|r| !r.is_empty()), self.manager())
        else {
            return Ok(());
        };
        let block = |next: Option<GoalResumeNext>| {
            manager.block(&task.id, &with_goal_resume(stopped, next, &task.prompt))
        };
        let goal = ("goalRootId", MetaValue::from(root_id));
        let no_logger = |e: sb_log::logger::NotInitialized| AppError::new(e.to_string());

        // A cancelled lineage outranks every automatic continuation.
        if self.is_lineage_cancelled(task) {
            block(None)?;
            log::safe(
                Level::Info,
                "Goal auto-resume abandoned — the lineage was cancelled",
                &[("taskId", task.id.as_str().into()), goal],
            );
            return Ok(());
        }

        // A question waits for a person; block and question go out as one message.
        if node_outcomes
            .iter()
            .any(|outcome| matches(QUESTION_CODE_RE, "i", outcome))
        {
            manager.announce_blocked_once(&task.id, &mut || {
                block(None)?;
                if task.origin != Some(TaskOrigin::Daemon) {
                    // Visibility is best-effort.
                    let notice = question_notice_for(task.campaign_id.as_deref(), false);
                    let _ = manager.append_task_notice(&task.id, &notice.into());
                }
                Ok(())
            })?;
            log::strict(
                Level::Warn,
                "Goal paused on a question for the user — auto-resume skipped",
                &[goal],
            )
            .map_err(no_logger)?;
            return Ok(());
        }

        // Into a full outage a resume burns its budget on nothing: the mission keep-alive
        // waits the outage out.
        let outage_ms = self.all_providers_cooling_down_ms();
        if outage_ms > 0.0 {
            block(None)?;
            log::strict(
                Level::Info,
                "Goal auto-resume deferred — all providers cooling down",
                &[goal, ("waitMs", outage_ms.into())],
            )
            .map_err(no_logger)?;
            self.schedule_mission_keep_alive(task, &"All providers are in cooldown".into(), None)?;
            return Ok(());
        }

        // The budget belongs to the lineage, not to one goal tree.
        let budget_key = self.lineage_root_task_id(task)?;
        let state = self
            .mission
            .auto_resume_state
            .borrow()
            .get(&budget_key)
            .copied()
            .unwrap_or(AutoResumeState {
                attempts: 0.0,
                replans: 0.0,
                previous_succeeded: 0.0,
            });
        // Cumulative progress: a retry does not dispatch completed nodes again.
        let progressed = self.completed_node_count(root_id).unwrap_or(succeeded);
        let decision = decide_auto_resume(state, progressed);

        if decision.action == AutoResumeAction::Stop {
            log::strict(
                Level::Warn,
                "Blocked goal left for a person",
                &[
                    goal,
                    ("attempts", state.attempts.into()),
                    ("replans", state.replans.into()),
                    ("reason", decision.reason.as_str().into()),
                ],
            )
            .map_err(no_logger)?;
            self.mission
                .auto_resume_state
                .borrow_mut()
                .remove(&budget_key);
            manager.announce_blocked_once(&task.id, &mut || {
                block(None)?;
                // Tree-level retries are spent: the mission keeps going on the slow clock.
                if self.schedule_mission_keep_alive(task, &decision.reason.as_str().into(), None)? {
                    return Ok(());
                }
                let notice = format!(
                    "Goal stopped after {} resume(s) and {} replan(s): {}. This needs you — send instructions fixing the blocker.",
                    num(state.attempts),
                    num(state.replans),
                    decision.reason
                );
                let _ = manager.append_task_notice(&task.id, &notice.as_str().into());
                Ok(())
            })?;
            return Ok(());
        }

        let replanning = decision.action == AutoResumeAction::Replan;
        let next = GoalResumeNext {
            action: if replanning {
                GoalResumeKind::Replan
            } else {
                GoalResumeKind::Resume
            },
            attempt: if replanning {
                state.replans + 1.0
            } else {
                state.attempts + 1.0
            },
        };
        self.mission.auto_resume_state.borrow_mut().insert(
            budget_key,
            AutoResumeState {
                attempts: state.attempts + if replanning { 0.0 } else { 1.0 },
                replans: state.replans + if replanning { 1.0 } else { 0.0 },
                previous_succeeded: progressed,
            },
        );
        log::strict(
            Level::Info,
            if replanning {
                "Replanning a stalled goal instead of replaying it"
            } else {
                "Resuming blocked goal without waiting for a person"
            },
            &[
                goal.clone(),
                ("attempt", next.attempt.into()),
                ("reason", decision.reason.as_str().into()),
            ],
        )
        .map_err(no_logger)?;
        block(Some(next))?;
        submit_promised_resume(
            || {
                if replanning {
                    manager.replan_goal_root(root_id, node_outcomes)
                } else {
                    manager.retry_goal_root(root_id)
                }
            },
            |notice| manager.append_task_notice(&task.id, &notice.into()),
            |error| {
                log::strict(
                    Level::Error,
                    "Automatic resume failed to resubmit the goal",
                    &[
                        goal,
                        ("action", decision.action.as_str().into()),
                        ("error", error.message.into()),
                    ],
                )
                .map_err(no_logger)
            },
        );
        Ok(())
    }
}

/// What a keep-alive's wake remembers of the call that scheduled it.
struct Wake {
    key: String,
    attempt: f64,
    capped: bool,
    spend_attempt: bool,
}

/// What a timer's callback throws is an uncaught exception.
fn report_uncaught<T>(result: Result<T, AppError>) {
    if let Err(error) = result {
        uncaught(Thrown(error.message));
    }
}
