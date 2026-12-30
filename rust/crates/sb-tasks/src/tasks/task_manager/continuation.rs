//! Resume, retry and replan: the continuations of a task.

use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::tasks::types::{ACTIVE_STATUSES, Task, TaskStatus, get_task_conversation_key};
use sb_goals::goals::goal_resume::{prepare_tree_for_resume, prepare_tree_for_retry};
use sb_js::{JsString, js_join};

use super::lifecycle::{TaskManager, sanitize};
use super::replay_prompt::{ReplayMode, is_replay_prompt};
use super::submission::SubmitOptions;
use crate::Error;
use crate::js::{Level, log};
use crate::tasks::auto_resume::strip_retry_machinery;
use crate::tasks::prior_progress::format_prior_progress;
use crate::tasks::replan_context::completed_work_lines;

impl TaskManager {
    /// Resume a paused task.
    pub fn resume_task(&self, task_id: &str) -> Result<Option<Task>, Error> {
        let task = self.storage.load(task_id)?;
        let Some(task) = task.filter(|task| task.status == TaskStatus::Paused) else {
            return Ok(None);
        };

        let conversation_key = get_task_conversation_key(
            &task.chat_id,
            &task.channel_type,
            task.conversation_id.as_deref(),
        );
        self.executor.resume_conversation(&conversation_key)?;

        // A paused row whose lineage already continues (or finished) under a newer task is
        // history: resuming it replayed a delivered mission.
        if self.retire_if_superseded(&task) {
            return Ok(None);
        }

        if let Some(goal_root_id) = goal_root(&task) {
            return self.resume_goal_root(goal_root_id);
        }

        let child = self.submit_replay(&task, ReplayMode::Resume)?;
        Ok(Some(self.retire_resumed_parent(&task, child)))
    }

    /// Once the continuation is queued the paused parent is retired as "superseded"; a child the
    /// queue refused leaves the parent resumable.
    fn retire_resumed_parent(&self, parent: &Task, child: Task) -> Task {
        if parent.status != TaskStatus::Paused {
            return child;
        }
        let retired = (|| {
            if self.storage.load(&child.id)?.map(|t| t.status) == Some(TaskStatus::Failed) {
                return Ok(());
            }
            if self.storage.mark_superseded(&parent.id)? {
                log(
                    Level::Info,
                    "Paused task retired — its resume continues as a new task",
                    [
                        ("taskId", parent.id.as_str().into()),
                        ("continuedAs", child.id.as_str().into()),
                    ],
                );
            }
            Ok::<(), Error>(())
        })();
        if let Err(error) = retired {
            // Bookkeeping only: the continuation is already queued.
            log(
                Level::Warn,
                "Could not retire a resumed task",
                [
                    ("taskId", parent.id.as_str().into()),
                    ("error", error.message().into()),
                ],
            );
        }
        child
    }

    /// Retire a paused row when a newer task of its lineage is live or completed. True when the
    /// row was retired.
    pub(super) fn retire_if_superseded(&self, task: &Task) -> bool {
        if task.status != TaskStatus::Paused {
            return false;
        }
        let retire = || -> Result<bool, Error> {
            let Some(latest) = self.storage.find_latest_descendant(&task.id)? else {
                return Ok(false);
            };
            if latest.id == task.id {
                return Ok(false);
            }
            if latest.status != TaskStatus::Completed && !ACTIVE_STATUSES.contains(&latest.status) {
                return Ok(false);
            }
            if !self.storage.mark_superseded(&task.id)? {
                return Ok(false);
            }
            log(
                Level::Info,
                "Paused task retired — a newer task in its lineage continues or finished it",
                [
                    ("taskId", task.id.as_str().into()),
                    ("latestTaskId", latest.id.as_str().into()),
                    ("latestStatus", latest.status.as_str().into()),
                ],
            );
            Ok(true)
        };
        retire().unwrap_or(false)
    }

    /// The submit options every continuation inherits from the task it continues.
    fn continuation_options(&self, task: &Task) -> SubmitOptions {
        SubmitOptions {
            origin: Some(task.origin.unwrap_or(TaskOrigin::User)),
            trigger_name: task.trigger_name.clone(),
            conversation_id: task.conversation_id.clone(),
            user_id: task.user_id.clone(),
            agent_id: task.agent_id.clone(),
            campaign_id: task.campaign_id.clone(),
            orchestrator: self.replay_orchestrator(task),
            workspace_policy: task.workspace_policy,
            supervisor_mode: task.supervisor_mode,
            user_content: task.user_content.clone(),
            attachments: task.attachments.clone(),
            parent_id: Some(task.id.clone()),
            goal_tree: None,
            force_shared_planning: None,
            goal_root_id: None,
        }
    }

    /// Submits the replay prompt of `task` as its continuation.
    fn submit_replay(&self, task: &Task, mode: ReplayMode) -> Result<Task, Error> {
        let prompt = self.build_replay_prompt(task, mode)?;
        let options = SubmitOptions {
            force_shared_planning: Self::replay_forces_shared_planning(task),
            ..self.continuation_options(task)
        };
        self.submit(&task.chat_id, &task.channel_type, &prompt, options)
    }

    /// The prompt a replay should quote: the task's own when it is not itself a replay, else the
    /// nearest ancestor's that is not (bounded walk; the lineage root as the last resort).
    pub(super) fn original_prompt_for(&self, task: &Task) -> JsString {
        let mut current = Some(task.clone());
        let mut depth = 0;
        while let Some(node) = current.take() {
            if depth >= 64 {
                break;
            }
            depth += 1;
            if !is_replay_prompt(&node.prompt) {
                return node.prompt;
            }
            let Some(parent) = node.parent_id.filter(|p| !p.is_empty()) else {
                break;
            };
            current = match self.storage.load(&parent) {
                Ok(parent) => parent,
                Err(_) => break,
            };
        }
        // Lineage lookup is best-effort; the task's own prompt still works.
        let root = self
            .storage
            .find_lineage_root_id(&task.id)
            .ok()
            .flatten()
            .filter(|root| !root.is_empty() && *root != task.id)
            .and_then(|root| self.storage.load(&root).ok().flatten());
        match root {
            Some(root) if !root.prompt.is_empty() => root.prompt,
            _ => task.prompt.clone(),
        }
    }

    pub fn retry_task(&self, task_id: &str) -> Result<Option<Task>, Error> {
        let task = self.storage.load(task_id)?;
        let Some(task) = task.filter(|task| !is_running_or_done(task)) else {
            return Ok(None);
        };

        if let Some(goal_root_id) = goal_root(&task) {
            return self.retry_goal_root(goal_root_id, None);
        }

        Ok(Some(self.submit_replay(&task, ReplayMode::Retry)?))
    }

    pub fn retry_goal_root(
        &self,
        goal_root_id: &str,
        node_id: Option<&str>,
    ) -> Result<Option<Task>, Error> {
        let task = self.storage.find_latest_by_goal_root(goal_root_id)?;
        let Some(task) = task.filter(|task| !is_running_or_done(task)) else {
            return Ok(None);
        };
        let Some(tree) = self.tree(goal_root_id)? else {
            return Ok(Some(self.submit_replay(&task, ReplayMode::Retry)?));
        };

        let options = SubmitOptions {
            goal_tree: Some(prepare_tree_for_retry(&tree, node_id)),
            goal_root_id: Some(goal_root_id.to_owned()),
            force_shared_planning: Some(true),
            ..self.continuation_options(&task)
        };
        let child = self.submit(&task.chat_id, &task.channel_type, &task.prompt, options)?;
        Ok(Some(child))
    }

    /// Plan a stalled goal again from scratch, with the failure reasons as input: submitted
    /// without a goal tree, so decomposition runs afresh.
    pub fn replan_goal_root(
        &self,
        goal_root_id: &str,
        failure_reasons: &[JsString],
    ) -> Result<Option<Task>, Error> {
        let task = self.storage.find_latest_by_goal_root(goal_root_id)?;
        let Some(task) = task.filter(|task| !is_running_or_done(task)) else {
            return Ok(None);
        };

        let mut lines = vec![self.build_replay_prompt(&task, ReplayMode::Replan)?];
        if !failure_reasons.is_empty() {
            lines.push(JsString::new());
            lines.push("What the last two rounds could not get past:".into());
            for reason in failure_reasons.iter().take(10) {
                let mut line = JsString::from("- ");
                line.push(&sanitize(reason)?);
                lines.push(line);
            }
        }
        // Best-effort enrichment.
        if let Ok(tree) = self.tree(goal_root_id) {
            lines.extend(completed_work_lines(tree.as_ref()));
        }

        let options = SubmitOptions {
            force_shared_planning: Some(true),
            ..self.continuation_options(&task)
        };
        let prompt = js_join(&lines, "\n");
        Ok(Some(self.submit(
            &task.chat_id,
            &task.channel_type,
            &prompt,
            options,
        )?))
    }

    pub fn resume_goal_root(&self, goal_root_id: &str) -> Result<Option<Task>, Error> {
        // PAUSED IS THE RESUME CASE, though it sits among the active statuses.
        let Some(task) = self.storage.find_latest_by_goal_root(goal_root_id)? else {
            return Ok(None);
        };
        let still_running =
            ACTIVE_STATUSES.contains(&task.status) && task.status != TaskStatus::Paused;
        if still_running || task.status == TaskStatus::Completed {
            return Ok(None);
        }
        let Some(tree) = self.tree(goal_root_id)? else {
            let child = self.submit_replay(&task, ReplayMode::Resume)?;
            return Ok(Some(self.retire_resumed_parent(&task, child)));
        };

        let replay_tree = if task.status == TaskStatus::Blocked {
            prepare_tree_for_retry(&tree, None)
        } else {
            prepare_tree_for_resume(&tree)
        };
        let options = SubmitOptions {
            goal_tree: Some(replay_tree),
            goal_root_id: Some(goal_root_id.to_owned()),
            force_shared_planning: Some(true),
            ..self.continuation_options(&task)
        };
        let child = self.submit(&task.chat_id, &task.channel_type, &task.prompt, options)?;
        Ok(Some(self.retire_resumed_parent(&task, child)))
    }

    fn tree(
        &self,
        goal_root_id: &str,
    ) -> Result<Option<sb_contracts::goals::types::GoalTree>, Error> {
        match &self.goal_storage {
            Some(storage) => Ok(storage.get_tree(goal_root_id)?),
            None => Ok(None),
        }
    }

    /// Compact "what the previous run already achieved" block for a follow-up submission; ""
    /// when nothing usable is known.
    pub fn prior_progress_summary(&self, task_id: &str) -> JsString {
        let summary = || -> Result<JsString, Error> {
            let latest = match self.find_latest_lineage_task(task_id)? {
                Some(task) => Some(task),
                None => self.get_status(task_id)?,
            };
            let Some(latest) = latest else {
                return Ok(JsString::new());
            };
            let touched = self.touched_files(&latest.id, 30)?;
            let result = strip_retry_machinery(&latest.result.unwrap_or_default());
            let tail = result.slice(-400, None);
            Ok(format_prior_progress(&touched, &tail))
        };
        summary().unwrap_or_default()
    }

    /// `(checkpoint?.touchedFiles ?? []).slice(0, max)`, each as a template writes it.
    pub(super) fn touched_files(&self, task_id: &str, max: usize) -> Result<Vec<JsString>, Error> {
        let Some(store) = self.checkpoints() else {
            return Ok(Vec::new());
        };
        let checkpoint = store.load_by_task_id_sync(&task_id.into())?;
        let files = checkpoint
            .as_ref()
            .and_then(|cp| cp.as_object().get("touchedFiles"))
            .and_then(sb_js::json::Value::as_array)
            .unwrap_or_default();
        Ok(files
            .iter()
            .take(max)
            .map(|file| match file.as_str() {
                Some(text) => Ok(text.clone()),
                None => {
                    let mut depth = sb_js::DepthGuard::new(64);
                    let text = sb_js::template_string(file, &mut depth)
                        .map_err(sb_records::store_error::StoreError::from)?;
                    Ok(text.as_str().into())
                }
            })
            .collect::<Result<_, Error>>()?)
    }
}

/// `task.goalRootId`, where it is truthy.
fn goal_root(task: &Task) -> Option<&str> {
    task.goal_root_id.as_deref().filter(|id| !id.is_empty())
}

fn is_running_or_done(task: &Task) -> bool {
    ACTIVE_STATUSES.contains(&task.status) || task.status == TaskStatus::Completed
}
