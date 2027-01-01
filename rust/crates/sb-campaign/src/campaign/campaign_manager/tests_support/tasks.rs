//! The one fake task manager: `FakeTaskManager` of `campaign-manager.test.ts`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::tasks::test_verdict::TaskTestVerdict;
use sb_contracts::tasks::types::{Task, TaskCancelReason, TaskStatus};
use sb_js::JsString;
use sb_tasks::tasks::task_manager::SubmitOptions;

use super::{blank_task, js, now_ms};
use crate::campaign::campaign_manager::tasks::{CampaignTasks, SettleListener};

type Listening = (u64, &'static str, Rc<SettleListener>);

/// Maps the original iterates keep their insertion order.
#[derive(Default)]
struct State {
    /// Whole rows a case handed in, answered as they are.
    given: Vec<Task>,
    /// The chat and prompt of each submit.
    submitted: Vec<(String, JsString)>,
    resumed: Vec<String>,
    counter: usize,
    statuses: Vec<(String, TaskStatus)>,
    /// `child, parent`.
    parents: Vec<(String, String)>,
    chats: HashMap<String, String>,
    results: HashMap<String, JsString>,
    prompts: HashMap<String, JsString>,
    created_ats: HashMap<String, f64>,
    updated_ats: HashMap<String, f64>,
    verifications: HashMap<String, TaskTestVerdict>,
    cancelled: Vec<String>,
    cancel_reasons: HashMap<String, Option<TaskCancelReason>>,
    progress_blocks: HashMap<String, JsString>,
    /// Every `getStatus` asked for, while a case records them.
    asked: Option<Vec<String>>,
    listeners: Vec<Listening>,
    next_listener: u64,
}

impl State {
    fn status(&self, id: &str) -> Option<TaskStatus> {
        self.statuses
            .iter()
            .find(|(at, _)| at == id)
            .map(|(_, s)| *s)
    }

    fn set_status(&mut self, id: &str, status: TaskStatus) {
        match self.statuses.iter_mut().find(|(at, _)| at == id) {
            Some(entry) => entry.1 = status,
            None => self.statuses.push((id.to_owned(), status)),
        }
    }

    fn parent(&self, id: &str) -> Option<String> {
        self.parents
            .iter()
            .find(|(at, _)| at == id)
            .map(|(_, p)| p.clone())
    }

    fn set_parent(&mut self, id: &str, parent: &str) {
        match self.parents.iter_mut().find(|(at, _)| at == id) {
            Some(entry) => entry.1 = parent.to_owned(),
            None => self.parents.push((id.to_owned(), parent.to_owned())),
        }
    }

    /// The second `findLineageRootId` of the original, which is the one that counts.
    fn root(&self, id: &str) -> String {
        let mut current = id.to_owned();
        while let Some(parent) = self.parent(&current) {
            current = parent;
        }
        current
    }

    fn in_lineage(&self, root: &str, id: &str) -> bool {
        let mut current = Some(id.to_owned());
        while let Some(at) = current {
            if at == root {
                return true;
            }
            current = self.parent(&at);
        }
        false
    }

    /// The newest child of `id`: what the stub mocks' `parent -> child` map holds.
    fn child(&self, id: &str) -> Option<String> {
        self.parents
            .iter()
            .rev()
            .find(|(_, parent)| parent == id)
            .map(|(child, _)| child.clone())
    }
}

/// `FakeTaskManager`. With `stub` it is the smaller mock of the other original files instead:
/// `emit` only tells the listeners, `cancel`, the lists and the resumes answer nothing, a root is
/// absent for a task without a parent, and a retry is a submit of its own.
#[derive(Default)]
pub(crate) struct FakeTasks {
    state: RefCell<State>,
    stub: bool,
    /// The status a submitted task has, where it is not `executing`.
    pub(crate) initial_status: Cell<Option<TaskStatus>>,
    /// `onTaskCompleted`.
    on_completed: RefCell<Option<Rc<dyn Fn()>>>,
}

impl FakeTasks {
    pub(crate) fn stub() -> Self {
        Self {
            stub: true,
            ..Self::default()
        }
    }

    /// `onTaskCompleted = hook`.
    pub(crate) fn on_task_completed(&self, hook: impl Fn() + 'static) {
        *self.on_completed.borrow_mut() = Some(Rc::new(hook));
    }

    /// The number of submits so far.
    pub(crate) fn submitted(&self) -> usize {
        self.state.borrow().submitted.len()
    }

    /// Every submitted prompt.
    pub(crate) fn submitted_prompts(&self) -> Vec<String> {
        (0..self.submitted()).map(|at| self.prompt(at)).collect()
    }

    /// `tasks.cancel(id, { reason })` as a case calls it.
    pub(crate) fn cancel_task(&self, id: &str, reason: Option<TaskCancelReason>) {
        CampaignTasks::cancel(self, id, reason).unwrap();
    }

    /// `submitted[at].prompt`.
    pub(crate) fn prompt(&self, at: usize) -> String {
        self.state.borrow().submitted[at].1.to_string_lossy()
    }

    /// `submitted.at(-1).prompt`.
    pub(crate) fn last_prompt(&self) -> String {
        self.prompt(self.submitted() - 1)
    }

    pub(crate) fn prompts_holding(&self, part: &str) -> usize {
        (0..self.submitted())
            .filter(|at| self.prompt(*at).contains(part))
            .count()
    }

    pub(crate) fn cancelled(&self) -> Vec<String> {
        self.state.borrow().cancelled.clone()
    }

    pub(crate) fn was_cancelled(&self, id: &str) -> bool {
        self.state.borrow().cancelled.iter().any(|at| at == id)
    }

    /// `cancelReasons.get(id)`.
    pub(crate) fn cancel_reason(&self, id: &str) -> Option<TaskCancelReason> {
        self.state
            .borrow()
            .cancel_reasons
            .get(id)
            .copied()
            .flatten()
    }

    pub(crate) fn resumed(&self) -> Vec<String> {
        self.state.borrow().resumed.clone()
    }

    pub(crate) fn was_resumed(&self, id: &str) -> bool {
        self.state.borrow().resumed.iter().any(|at| at == id)
    }

    pub(crate) fn mark_resumed(&self, id: &str) {
        self.state.borrow_mut().resumed.push(id.to_owned());
    }

    pub(crate) fn parent_of(&self, id: &str) -> Option<String> {
        self.state.borrow().parent(id)
    }

    pub(crate) fn mark_terminal(&self, id: &str, status: TaskStatus) {
        self.state.borrow_mut().set_status(id, status);
    }

    /// `markTerminal(taskId, status, result)`.
    pub(crate) fn mark_terminal_with(&self, id: &str, status: TaskStatus, result: &str) {
        self.mark_terminal(id, status);
        self.set_result(id, result);
    }

    /// Every task's status, in the order the tasks appeared.
    pub(crate) fn statuses(&self) -> Vec<(String, TaskStatus)> {
        self.state.borrow().statuses.clone()
    }

    pub(crate) fn set_result(&self, id: &str, result: &str) {
        let mut state = self.state.borrow_mut();
        state.results.insert(id.to_owned(), js(result));
    }

    pub(crate) fn set_prompt(&self, id: &str, prompt: &str) {
        let mut state = self.state.borrow_mut();
        state.prompts.insert(id.to_owned(), js(prompt));
    }

    pub(crate) fn set_created_at(&self, id: &str, at: f64) {
        self.state
            .borrow_mut()
            .created_ats
            .insert(id.to_owned(), at);
    }

    pub(crate) fn set_updated_at(&self, id: &str, at: f64) {
        self.state
            .borrow_mut()
            .updated_ats
            .insert(id.to_owned(), at);
    }

    pub(crate) fn set_progress_block(&self, id: &str, block: JsString) {
        let mut state = self.state.borrow_mut();
        state.progress_blocks.insert(id.to_owned(), block);
    }

    pub(crate) fn set_verification(&self, id: &str, verdict: TaskTestVerdict) {
        let mut state = self.state.borrow_mut();
        state.verifications.insert(id.to_owned(), verdict);
    }

    /// A verification of a green run that says `detail`.
    pub(crate) fn set_green_run(&self, id: &str, detail: &str, unfiltered: bool) {
        self.set_verification(
            id,
            TaskTestVerdict {
                tests_green: Some(true),
                detail: js(detail),
                unfiltered: Some(unfiltered),
                ..TaskTestVerdict::default()
            },
        );
    }

    pub(crate) fn record_asked(&self) {
        self.state.borrow_mut().asked = Some(Vec::new());
    }

    pub(crate) fn asked(&self) -> Vec<String> {
        self.state.borrow_mut().asked.take().unwrap_or_default()
    }

    /// `submit` as a case itself calls it; the new id.
    pub(crate) fn submit_as_case(&self, chat_id: &str, prompt: &str) -> String {
        CampaignTasks::submit(self, chat_id, "cli", &js(prompt), SubmitOptions::default())
            .unwrap()
            .id
    }

    /// `submit(chatId, "cli", prompt, { parentId })`.
    pub(crate) fn submit_retry(&self, chat_id: &str, prompt: &str, parent: &str) -> String {
        let options = SubmitOptions {
            parent_id: Some(parent.to_owned()),
            ..SubmitOptions::default()
        };
        CampaignTasks::submit(self, chat_id, "cli", &js(prompt), options)
            .unwrap()
            .id
    }

    /// `addRetry(parentId, status)`: a retry the executor minted; no submit of the campaign's.
    pub(crate) fn add_retry(&self, parent_id: &str, status: TaskStatus) -> String {
        let mut state = self.state.borrow_mut();
        state.counter += 1;
        let id = format!("task_{}", state.counter);
        state.set_status(&id, status);
        state.set_parent(&id, parent_id);
        if let Some(inherited) = state.prompts.get(parent_id).cloned()
            && !inherited.is_empty()
        {
            state.prompts.insert(id.clone(), inherited);
        }
        id
    }

    /// A run of the stub mock resumed under a new task, as a retry of `id`.
    pub(crate) fn retry(&self, id: &str) -> Task {
        let parent = self.row(id).unwrap();
        let child = self.submit_retry(&parent.chat_id, &parent.prompt.to_string_lossy(), id);
        self.row(&child).unwrap()
    }

    /// `rows.push(task)`: a row the case brings whole, such as one of an export.
    pub(crate) fn give_row(&self, task: Task) {
        self.state.borrow_mut().given.push(task);
    }

    /// The row of a task, as `getStatus` answers it.
    pub(crate) fn row(&self, id: &str) -> Option<Task> {
        let state = self.state.borrow();
        if let Some(task) = state.given.iter().find(|task| task.id == id) {
            return Some(task.clone());
        }
        let mut task = blank_task(id, "", state.status(id)?);
        task.result = state.results.get(id).cloned();
        task.created_at = state.created_ats.get(id).copied().unwrap_or_else(now_ms);
        task.updated_at = state.updated_ats.get(id).copied().unwrap_or_else(now_ms);
        task.verification = state.verifications.get(id).cloned();
        task.cancel_reason = state.cancel_reasons.get(id).copied().flatten();
        if self.stub {
            task.chat_id = state.chats.get(id).cloned().unwrap_or_default();
            task.prompt = state.prompts.get(id).cloned().unwrap_or_default();
        } else {
            task.parent_id = state.parent(id);
        }
        Some(task)
    }

    /// Every listener still attached.
    pub(crate) fn listeners(&self) -> usize {
        self.state.borrow().listeners.len()
    }

    pub(crate) fn listener_count(&self, event: &str) -> usize {
        let state = self.state.borrow();
        state.listeners.iter().filter(|l| l.1 == event).count()
    }

    /// `emit(event, taskId, payload)`: the status follows, then the listeners hear it.
    pub(crate) fn emit(&self, event: &str, task_id: &str, payload: &str) {
        if !self.stub {
            let status = match event {
                "task:failed" => Some(TaskStatus::Failed),
                "task:blocked" => Some(TaskStatus::Blocked),
                "task:cancelled" => Some(TaskStatus::Cancelled),
                "task:completed" => Some(TaskStatus::Completed),
                _ => None,
            };
            if let Some(status) = status {
                self.state.borrow_mut().set_status(task_id, status);
            }
            if status == Some(TaskStatus::Completed) {
                self.set_result(task_id, payload);
                let hook = self.on_completed.borrow().clone();
                if let Some(hook) = hook {
                    hook();
                }
            }
        }
        let hearing: Vec<_> = self
            .state
            .borrow()
            .listeners
            .iter()
            .filter(|l| l.1 == event)
            .map(|l| l.2.clone())
            .collect();
        for listener in hearing {
            listener(task_id, &js(payload)).unwrap();
        }
    }
}

impl CampaignTasks for FakeTasks {
    fn submit(
        &self,
        chat_id: &str,
        _channel_type: &str,
        prompt: &JsString,
        options: SubmitOptions,
    ) -> Result<Task, AppError> {
        let id = {
            let mut state = self.state.borrow_mut();
            state.counter += 1;
            let id = format!("task_{}", state.counter);
            state.submitted.push((chat_id.to_owned(), prompt.clone()));
            state.chats.insert(id.clone(), chat_id.to_owned());
            state.prompts.insert(id.clone(), prompt.clone());
            let status = self.initial_status.get().unwrap_or(TaskStatus::Executing);
            state.set_status(&id, status);
            let now = now_ms();
            state.created_ats.insert(id.clone(), now);
            if self.stub {
                state.updated_ats.insert(id.clone(), now);
            }
            if let Some(parent) = options.parent_id.as_deref().filter(|p| !p.is_empty()) {
                state.set_parent(&id, parent);
            }
            id
        };
        if self.stub {
            return Ok(self.row(&id).unwrap());
        }
        Ok(blank_task(&id, chat_id, TaskStatus::Executing))
    }

    fn get_status(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        if let Some(asked) = self.state.borrow_mut().asked.as_mut() {
            asked.push(task_id.to_owned());
        }
        Ok(self.row(task_id))
    }

    fn find_latest_lineage_task(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        let latest = {
            let state = self.state.borrow();
            let mut latest = task_id.to_owned();
            if self.stub {
                while let Some(child) = state.child(&latest) {
                    latest = child;
                }
            } else {
                for (child, parent) in &state.parents {
                    if state.in_lineage(task_id, parent) || parent == task_id {
                        latest.clone_from(child);
                    }
                }
            }
            latest
        };
        self.get_status(&latest)
    }

    fn find_lineage_root_id(&self, task_id: &str) -> Result<Option<String>, AppError> {
        let state = self.state.borrow();
        if self.stub {
            let mut root = None;
            let mut at = task_id.to_owned();
            while let Some(parent) = state.parent(&at) {
                if state.child(&parent).as_deref() != Some(at.as_str()) {
                    break;
                }
                root = Some(parent.clone());
                at = parent;
            }
            return Ok(root);
        }
        Ok(Some(state.root(task_id)))
    }

    fn is_in_lineage(&self, root_id: &str, task_id: &str) -> Result<bool, AppError> {
        let state = self.state.borrow();
        if self.stub {
            let mut at = Some(root_id.to_owned());
            while let Some(id) = at {
                if id == task_id {
                    return Ok(true);
                }
                at = state.child(&id);
            }
            return Ok(false);
        }
        Ok(state.in_lineage(root_id, task_id))
    }

    fn lineage_has_deliberate_stop(&self, task_id: &str) -> Result<bool, AppError> {
        if self.stub {
            return Ok(false);
        }
        let state = self.state.borrow();
        let root = state.root(task_id);
        Ok(state.statuses.iter().any(|(id, status)| {
            *status == TaskStatus::Cancelled
                && state.cancel_reasons.get(id).copied().flatten() == Some(TaskCancelReason::User)
                && (*id == root || state.in_lineage(&root, id))
        }))
    }

    fn list_live_in_lineage(&self, task_id: &str) -> Result<Vec<Task>, AppError> {
        if self.stub {
            return Ok(Vec::new());
        }
        let state = self.state.borrow();
        let root = state.root(task_id);
        Ok(state
            .statuses
            .iter()
            .filter(|(id, status)| {
                !matches!(
                    status,
                    TaskStatus::Completed | TaskStatus::Cancelled | TaskStatus::Failed
                ) && (*id == root || state.in_lineage(&root, id))
            })
            .map(|(id, status)| blank_task(id, "", *status))
            .collect())
    }

    fn list_tasks(&self, chat_id: &str, limit: f64) -> Result<Vec<Task>, AppError> {
        if self.stub {
            return Ok(Vec::new());
        }
        let state = self.state.borrow();
        // `slice(-limit)`: a limit of nothing takes all.
        let skip = if limit >= 1.0 {
            state.statuses.len().saturating_sub(limit as usize)
        } else {
            0
        };
        Ok(state.statuses[skip..]
            .iter()
            .map(|(id, status)| {
                let mut task = blank_task(id, chat_id, *status);
                task.prompt = state.prompts.get(id).cloned().unwrap_or_default();
                task
            })
            .collect())
    }

    /// The real manager refuses a terminal row, except to withdraw a supersession when a person
    /// cancels deliberately.
    fn cancel(&self, task_id: &str, reason: Option<TaskCancelReason>) -> Result<bool, AppError> {
        if self.stub {
            return Ok(false);
        }
        let mut state = self.state.borrow_mut();
        let current = state.status(task_id);
        if matches!(
            current,
            Some(TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Cancelled)
        ) {
            if current == Some(TaskStatus::Cancelled)
                && state.cancel_reasons.get(task_id).copied().flatten()
                    == Some(TaskCancelReason::Superseded)
                && reason == Some(TaskCancelReason::User)
            {
                state.cancel_reasons.insert(task_id.to_owned(), reason);
                state.cancelled.push(task_id.to_owned());
            }
            return Ok(false);
        }
        state.cancelled.push(task_id.to_owned());
        state.cancel_reasons.insert(task_id.to_owned(), reason);
        state.set_status(task_id, TaskStatus::Cancelled);
        Ok(true)
    }

    fn resume_task(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        if self.stub {
            return Ok(None);
        }
        self.mark_resumed(task_id);
        self.submit(
            "cli-local",
            "cli",
            &js(&format!("resumed:{task_id}")),
            SubmitOptions::default(),
        )
        .map(Some)
    }

    /// The original's fake has no `retryTask`.
    fn retry_task(&self, _task_id: &str) -> Result<Option<Task>, AppError> {
        if self.stub {
            return Ok(None);
        }
        Err(AppError::new(
            "this.taskManager.retryTask is not a function",
        ))
    }

    fn prior_progress_summary(&self, task_id: &str) -> Result<JsString, AppError> {
        let state = self.state.borrow();
        Ok(state
            .progress_blocks
            .get(task_id)
            .cloned()
            .unwrap_or_default())
    }

    fn on(&self, event: &'static str, listener: SettleListener) -> u64 {
        let mut state = self.state.borrow_mut();
        state.next_listener += 1;
        let id = state.next_listener;
        state.listeners.push((id, event, Rc::new(listener)));
        id
    }

    fn off(&self, event: &'static str, id: u64) {
        self.state
            .borrow_mut()
            .listeners
            .retain(|(at, e, _)| !(*at == id && *e == event));
    }
}
