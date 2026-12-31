//! The watchdog terminal and the reapers of stuck tasks and lost workspaces.

use std::fs;

use sb_contracts::AppError;
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_goals::tasks::progress_signals::has_turkish_hint;
use sb_js::JsString;
use sb_js::jsre::RegExp;
use sb_log::logger::Level;
use sb_rt::{AbortReason, AbortSignal};
use sb_values::tasks::interruption::{SHUTDOWN_ABORT_REASON, mark_system_interruption};

use super::log;
use super::scheduler::BackgroundExecutor;

/// The task inactivity window must be at least this multiple of the per-call stream window.
pub const MIN_INACTIVITY_OVER_STREAM_RATIO: f64 = 2.0;

/// A stop that waits on a person: an escalation, or a question the run asked.
const AWAITS_A_PERSON_RE: &str = r"MISSION STOPPED|Paused on a question|Reply with guidance|ask_user|needs? (?:your|a person'?s?) (?:input|answer|guidance)";

/// Executing tasks whose last progress is older than this are considered wedged.
const STUCK_TASK_MS: f64 = 60.0 * 60_000.0;

pub(super) fn awaits_a_person(text: &JsString) -> bool {
    RegExp::from_str(AWAITS_A_PERSON_RE, "i").is_ok_and(|mut re| re.test(text.units()))
}

/// `reason instanceof Error ? reason.message : String(reason ?? "")`.
pub(super) fn reason_text(reason: Option<&AbortReason>) -> String {
    match reason {
        None => String::new(),
        Some(AbortReason::Aborted) => "This operation was aborted".to_owned(),
        Some(AbortReason::TimedOut) => "The operation was aborted due to timeout".to_owned(),
        Some(AbortReason::Cancelled(_)) => "[object Object]".to_owned(),
        Some(AbortReason::Other(message)) => message.to_string(),
    }
}

impl BackgroundExecutor {
    /// An aborted run reached a terminal early return: silent for a person's cancel, else the
    /// terminal block the chat would otherwise never get. True when one was emitted (or the
    /// reaper's stands).
    pub(super) fn settle_watchdog_abort_if_hung(
        &self,
        task: &Task,
        external_signal: Option<&AbortSignal>,
        abort_reason: Option<&AbortReason>,
    ) -> Result<bool, AppError> {
        // A genuine external cancel: stay silent.
        match external_signal {
            None => return Ok(false),
            Some(signal) if signal.aborted() => return Ok(false),
            Some(_) => {}
        }
        let Some(manager) = self.manager() else {
            return Ok(false);
        };
        let strict = |level, message: &str, fields: log::Fields<'_>| {
            log::strict(level, message, fields).map_err(|e| AppError::new(e.to_string()))
        };
        // A reaper already wrote the terminal before this run rejected.
        if self.mission.reaped_inflight.borrow_mut().remove(&task.id) {
            strict(
                Level::Info,
                "Reaped task settled — the reaper's terminal stands, watchdog terminal withheld",
                &[
                    ("taskId", task.id.as_str().into()),
                    ("reason", reason_text(abort_reason).into()),
                ],
            )?;
            return Ok(true);
        }

        // Stalling is claimed only when the abort came from the inactivity timer.
        let reason = reason_text(abort_reason);
        let stalled = RegExp::from_str("made no progress", "i")
            .is_ok_and(|mut re| re.test(&reason.encode_utf16().collect::<Vec<_>>()));
        strict(
            Level::Warn,
            "Task aborted without a user cancel",
            &[
                ("taskId", task.id.as_str().into()),
                (
                    "reason",
                    if reason.is_empty() {
                        "(no reason recorded)".into()
                    } else {
                        reason.as_str().into()
                    },
                ),
                (
                    "classifiedAs",
                    if stalled {
                        "inactivity-watchdog"
                    } else {
                        "other"
                    }
                    .into(),
                ),
            ],
        )?;

        let turkish = has_turkish_hint(&task.prompt);
        let said = if reason.is_empty() {
            String::new()
        } else {
            format!(" ({reason})")
        };
        let message = match (stalled, turkish) {
            (true, true) => "Görev ilerleme kaydetmeden takıldı, bu yüzden durduruldu. Lütfen tekrar deneyin ya da isteği daha küçük adımlara bölün.".to_owned(),
            (true, false) => "The task stalled without making progress, so it was stopped. Please try again or break the request into smaller steps.".to_owned(),
            (false, true) => format!("Görev tamamlanmadan durduruldu{said}. Yapılan değişiklikler korundu."),
            (false, false) => format!("The task was stopped before it finished{said}. Any changes it made have been kept."),
        };
        let message = JsString::from(message.as_str());
        // A shutdown's interruption is stamped, so that readers need not look for words.
        let message = if reason == SHUTDOWN_ABORT_REASON {
            mark_system_interruption(&message)
        } else {
            message
        };
        manager.block(&task.id, &message)?;
        Ok(true)
    }

    /// Settle tasks whose workspace directory no longer exists.
    pub(super) fn reap_lost_workspaces(&self) -> Result<(), AppError> {
        let Some(manager) = self.manager() else {
            return Ok(());
        };
        let paths: Vec<(String, String)> = self
            .inflight_workspace_paths
            .borrow()
            .iter()
            .map(|(id, path)| (id.clone(), path.clone()))
            .collect();
        for (task_id, workspace_path) in paths {
            // `existsSync`.
            if fs::metadata(&workspace_path).is_ok() {
                continue;
            }
            let reason = format!("workspace directory is gone: {workspace_path}");
            self.inflight_workspace_paths.borrow_mut().remove(&task_id);
            let abort = AbortReason::Other(format!("Reaped: {reason}.").into());
            if !self.inflight.borrow().contains_key(&task_id) {
                // A supervisor node's own worktree: there is no row to fail; stop the run.
                let run = self.inflight_workspace_runs.borrow_mut().remove(&task_id);
                log::safe(
                    Level::Warn,
                    "Reaping run whose workspace vanished",
                    &[
                        ("runId", task_id.as_str().into()),
                        ("workspacePath", workspace_path.as_str().into()),
                        ("aborted", run.is_some().into()),
                    ],
                );
                if let Some(run) = run
                    && !run.signal().aborted()
                {
                    run.abort(abort);
                }
                continue;
            }
            log::safe(
                Level::Warn,
                "Reaping task whose workspace vanished",
                &[
                    ("taskId", task_id.as_str().into()),
                    ("workspacePath", workspace_path.as_str().into()),
                ],
            );
            let controller = self.inflight.borrow().get(&task_id).cloned();
            if let Some(controller) = controller
                && !controller.signal().aborted()
            {
                self.mission
                    .reaped_inflight
                    .borrow_mut()
                    .insert(task_id.clone());
                controller.abort(abort);
            }
            // Already settled: nothing to do.
            let _ = manager.fail(
                &task_id,
                &JsString::from(format!("Reaped: {reason}.").as_str()),
            );
            if let Some(task) = manager.get_status(&task_id)? {
                self.schedule_mission_keep_alive(&task, &JsString::from(reason.as_str()), None)?;
            }
        }
        Ok(())
    }

    pub(super) fn reap_stuck_tasks(&self) -> Result<(), AppError> {
        let Some(manager) = self.manager() else {
            return Ok(());
        };
        for task in manager.list_stuck_executing(STUCK_TASK_MS)? {
            // Only runs of this process are wedged; a row of a dead process is recovery's.
            if !self.inflight.borrow().contains_key(&task.id) {
                let updated = sb_js::date::to_iso_string(task.updated_at)
                    .ok_or_else(|| AppError::new("Invalid time value"))?;
                log::safe(
                    Level::Info,
                    "Reaper left a task alone — not executing in this process (recovery owns it)",
                    &[
                        ("taskId", task.id.as_str().into()),
                        ("updatedAt", updated.into()),
                    ],
                );
                continue;
            }
            let reason = format!(
                "no progress signal for {} minutes",
                sb_js::number::number_to_string((STUCK_TASK_MS / 60_000.0).round())
            );
            log::safe(
                Level::Warn,
                "Reaping stuck executing task",
                &[
                    ("taskId", task.id.as_str().into()),
                    ("reason", reason.as_str().into()),
                ],
            );
            // Work already waiting for this chat is the continuation.
            let has_pending = manager
                .list_tasks(&task.chat_id, 10.0)?
                .iter()
                .any(|t| t.status == TaskStatus::Pending);
            // Abort first, so that the run settles and frees its slot.
            let controller = self.inflight.borrow().get(&task.id).cloned();
            if let Some(controller) = controller
                && !controller.signal().aborted()
            {
                self.mission
                    .reaped_inflight
                    .borrow_mut()
                    .insert(task.id.clone());
                controller.abort(AbortReason::Other(format!("Reaped: {reason}.").into()));
            }
            let _ = manager.fail(
                &task.id,
                &JsString::from(format!("Reaped: {reason}.").as_str()),
            );
            if !has_pending {
                self.schedule_mission_keep_alive(&task, &JsString::from(reason.as_str()), None)?;
            }
        }
        Ok(())
    }
}
