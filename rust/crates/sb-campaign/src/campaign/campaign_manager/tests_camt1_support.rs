//! What `campaign-manager.test.ts` builds before its cases (lines 1-251 and the `beforeEach` of
//! its first suite): the fake task manager, the fake planner and the outside world of a manager.
//! Shared by the units that port that file.
//!
//! The clock is the real one, as in the original: the settle chains, the git calls and the file
//! times are all real, and a case waits for a state ([`wait_for`]).

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::SystemTime;

use sb_acceptance::campaign::campaign_storage::{
    CampaignStorage, CampaignStorageOptions, StoredCampaign,
};
use sb_acceptance::campaign::model::CampaignState;
use sb_acceptance::campaign::types::{
    MilestoneLadder, MilestonePlan, PlannedLadder, PlayerBuildEvidence,
};
use sb_config::config::scope_gate_mode::ScopeGateMode;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::channels::channel_messages_interface::Attachment;
use sb_contracts::tasks::test_verdict::TaskTestVerdict;
use sb_contracts::tasks::types::{Task, TaskCancelReason, TaskStatus};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_replay::TempDir;
use sb_sqlite::Db;
use sb_tasks::tasks::task_manager::SubmitOptions;

use super::commands::CampaignContext;
use super::manager::{RunAnswer, VisionProvider};
use super::planning::CampaignPlanning;
use super::scope_service::CompileVerdict;
use super::tasks::{CampaignTasks, SettleListener};
use super::{CampaignCell, CampaignManager, CampaignManagerOptions, CampaignMessenger};
use crate::Error;
use crate::campaign::campaign_planner::{
    CoverageGaps, CoverageIdentityOptions, CoverageMilestone, CoverageResolutionOptions,
};

/// `JSON.parse` of a literal of the case.
pub(super) fn json(text: &str) -> Value {
    sb_js::json::parse(text).unwrap()
}

pub(super) fn js(text: &str) -> JsString {
    JsString::from(text)
}

pub(super) fn iso_now() -> String {
    sb_js::date::to_iso_string(sb_rt::date_now()).unwrap()
}

/// `mkdirSync(dirname)` and `writeFileSync`.
pub(super) fn write(path: &str, body: &str) {
    let path = std::path::Path::new(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

/// `utimesSync(path, at, at)` with a time in epoch milliseconds.
pub(super) fn set_mtime(path: &str, at_ms: f64) {
    let at = SystemTime::UNIX_EPOCH + std::time::Duration::from_micros((at_ms * 1000.0) as u64);
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(at).unwrap();
}

/// `vi.waitFor`: the state now, or looked at again every 50 ms. The limit is long, for a loaded
/// machine.
pub(super) async fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = sb_rt::date_now() + 60_000.0;
    loop {
        if ok() {
            sb_rt::yield_now().await;
            return;
        }
        assert!(sb_rt::date_now() < deadline, "never happened: {what}");
        sb_rt::sleep(50.0).await;
    }
}

/// One entry of the fake's `submitted`.
#[derive(Clone, Debug)]
pub(super) struct Submitted {
    pub(super) chat_id: String,
    pub(super) prompt: String,
}

type Listening = (u64, &'static str, Rc<SettleListener>);

/// The state of `FakeTaskManager`. Maps the original iterates keep their insertion order.
#[derive(Default)]
pub(super) struct TaskState {
    pub(super) submitted: Vec<Submitted>,
    pub(super) resumed: Vec<String>,
    counter: usize,
    statuses: Vec<(String, TaskStatus)>,
    parents: Vec<(String, String)>,
    results: HashMap<String, JsString>,
    prompts: HashMap<String, JsString>,
    pub(super) created_ats: HashMap<String, f64>,
    pub(super) updated_ats: HashMap<String, f64>,
    pub(super) verifications: HashMap<String, TaskTestVerdict>,
    pub(super) cancelled: Vec<String>,
    pub(super) cancel_reasons: HashMap<String, Option<TaskCancelReason>>,
    pub(super) progress_blocks: HashMap<String, JsString>,
    listeners: Vec<Listening>,
    next_listener: u64,
}

impl TaskState {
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

    fn task(&self, id: &str, chat_id: &str) -> Task {
        Task {
            id: id.to_owned(),
            chat_id: chat_id.to_owned(),
            channel_type: String::new(),
            conversation_id: None,
            monitor_scope: None,
            user_id: None,
            goal_root_id: None,
            agent_id: None,
            campaign_id: None,
            title: JsString::new(),
            status: self.status(id).unwrap_or(TaskStatus::Executing),
            prompt: JsString::new(),
            result: None,
            verification: None,
            error: None,
            progress: Vec::new(),
            created_at: f64::NAN,
            updated_at: f64::NAN,
            cancel_reason: None,
            completed_at: None,
            parent_id: None,
            origin: None,
            trigger_name: None,
            workspace_policy: None,
            supervisor_mode: None,
            goal_tree: None,
            force_shared_planning: None,
            user_content: None,
            attachments: None,
            orchestrator: None,
        }
    }

    fn get(&self, id: &str) -> Option<Task> {
        self.status(id)?;
        let mut task = self.task(id, "");
        task.result = self.results.get(id).cloned();
        task.created_at = self
            .created_ats
            .get(id)
            .copied()
            .unwrap_or_else(sb_rt::date_now);
        task.updated_at = self
            .updated_ats
            .get(id)
            .copied()
            .unwrap_or_else(sb_rt::date_now);
        task.verification = self.verifications.get(id).cloned();
        task.parent_id = self.parent(id);
        task.cancel_reason = self.cancel_reasons.get(id).copied().flatten();
        Some(task)
    }
}

/// `FakeTaskManager`.
#[derive(Default)]
pub(super) struct FakeTasks {
    pub(super) state: RefCell<TaskState>,
    on_completed: RefCell<Option<Rc<dyn Fn()>>>,
}

impl FakeTasks {
    /// `new FakeTaskManager()`, with the `onTaskCompleted` of `beforeEach`: a sprint that ends
    /// has refreshed the play-through verdict and left its NUnit record.
    pub(super) fn settling_in(ctl: &Rc<Ctl>) -> Rc<Self> {
        let tasks = Rc::new(Self::default());
        let ctl = ctl.clone();
        tasks.on_task_completed(move || {
            let verdict = format!(
                "{}/Recordings/playthrough/playthrough-verdict.json",
                ctl.project_root
            );
            if std::path::Path::new(&verdict).exists() {
                set_mtime(&verdict, sb_rt::date_now());
            }
            ctl.write_run_record(&ctl.project_root, None);
        });
        tasks
    }

    fn next_id(state: &mut TaskState) -> String {
        state.counter += 1;
        format!("task_{}", state.counter)
    }

    /// `submit` as the case itself calls it; the new id.
    pub(super) fn submit_as_case(&self, chat_id: &str, prompt: &str) -> String {
        CampaignTasks::submit(self, chat_id, "cli", &js(prompt), SubmitOptions::default())
            .unwrap()
            .id
    }

    pub(super) fn submitted(&self) -> usize {
        self.state.borrow().submitted.len()
    }

    /// `submitted[at].prompt`.
    pub(super) fn prompt(&self, at: usize) -> String {
        self.state.borrow().submitted[at].prompt.clone()
    }

    /// `submitted.at(-1).prompt`.
    pub(super) fn last_prompt(&self) -> String {
        self.state.borrow().submitted.last().unwrap().prompt.clone()
    }

    pub(super) fn cancelled(&self, id: &str) -> bool {
        self.state.borrow().cancelled.iter().any(|at| at == id)
    }

    pub(super) fn all_cancelled(&self) -> Vec<String> {
        self.state.borrow().cancelled.clone()
    }

    pub(super) fn resumed(&self, id: &str) -> bool {
        self.state.borrow().resumed.iter().any(|at| at == id)
    }

    /// `cancelReasons.get(id)`.
    pub(super) fn cancel_reason(&self, id: &str) -> Option<TaskCancelReason> {
        self.state
            .borrow()
            .cancel_reasons
            .get(id)
            .copied()
            .flatten()
    }

    pub(super) fn mark_terminal(&self, id: &str, status: TaskStatus) {
        self.state.borrow_mut().set_status(id, status);
    }

    pub(super) fn set_result(&self, id: &str, result: &str) {
        self.state
            .borrow_mut()
            .results
            .insert(id.to_owned(), js(result));
    }

    pub(super) fn set_updated_at(&self, id: &str, at: f64) {
        self.state
            .borrow_mut()
            .updated_ats
            .insert(id.to_owned(), at);
    }

    pub(super) fn set_created_at(&self, id: &str, at: f64) {
        self.state
            .borrow_mut()
            .created_ats
            .insert(id.to_owned(), at);
    }

    pub(super) fn set_verification(&self, id: &str, verdict: TaskTestVerdict) {
        self.state
            .borrow_mut()
            .verifications
            .insert(id.to_owned(), verdict);
    }

    pub(super) fn add_retry(&self, parent_id: &str, status: TaskStatus) -> String {
        let mut state = self.state.borrow_mut();
        let id = Self::next_id(&mut state);
        state.set_status(&id, status);
        state.set_parent(&id, parent_id);
        if let Some(inherited) = state.prompts.get(parent_id).cloned() {
            state.prompts.insert(id.clone(), inherited);
        }
        id
    }

    /// `emit(event, taskId, payload)`: the status follows, then the listeners hear it.
    pub(super) fn emit(&self, event: &str, task_id: &str, payload: Option<&str>) {
        let completed = {
            let mut state = self.state.borrow_mut();
            let status = match event {
                "task:failed" => Some(TaskStatus::Failed),
                "task:blocked" => Some(TaskStatus::Blocked),
                "task:cancelled" => Some(TaskStatus::Cancelled),
                "task:completed" => Some(TaskStatus::Completed),
                _ => None,
            };
            if let Some(status) = status {
                state.set_status(task_id, status);
            }
            if event == "task:completed" {
                state
                    .results
                    .insert(task_id.to_owned(), js(payload.unwrap_or("")));
                true
            } else {
                false
            }
        };
        if completed {
            let hook = self.on_completed.borrow().clone();
            if let Some(hook) = hook {
                hook();
            }
        }
        let hearing: Vec<_> = self
            .state
            .borrow()
            .listeners
            .iter()
            .filter(|(_, at, _)| *at == event)
            .map(|(_, _, listener)| listener.clone())
            .collect();
        let payload = js(payload.unwrap_or(""));
        for listener in hearing {
            listener(task_id, &payload).unwrap();
        }
    }

    /// `onTaskCompleted = hook`.
    pub(super) fn on_task_completed(&self, hook: impl Fn() + 'static) {
        *self.on_completed.borrow_mut() = Some(Rc::new(hook));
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
        let mut state = self.state.borrow_mut();
        let id = Self::next_id(&mut state);
        state.submitted.push(Submitted {
            chat_id: chat_id.to_owned(),
            prompt: prompt.to_string_lossy(),
        });
        state.prompts.insert(id.clone(), prompt.clone());
        state.set_status(&id, TaskStatus::Executing);
        state.created_ats.insert(id.clone(), sb_rt::date_now());
        if let Some(parent) = options.parent_id.as_deref().filter(|p| !p.is_empty()) {
            state.set_parent(&id, parent);
        }
        Ok(state.task(&id, chat_id))
    }

    fn get_status(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        Ok(self.state.borrow().get(task_id))
    }

    fn find_latest_lineage_task(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        let state = self.state.borrow();
        let mut latest = task_id.to_owned();
        for (child, parent) in &state.parents {
            if state.in_lineage(task_id, parent) || parent == task_id {
                latest = child.clone();
            }
        }
        Ok(state.get(&latest))
    }

    fn find_lineage_root_id(&self, task_id: &str) -> Result<Option<String>, AppError> {
        Ok(Some(self.state.borrow().root(task_id)))
    }

    fn is_in_lineage(&self, root_id: &str, task_id: &str) -> Result<bool, AppError> {
        Ok(self.state.borrow().in_lineage(root_id, task_id))
    }

    fn lineage_has_deliberate_stop(&self, task_id: &str) -> Result<bool, AppError> {
        let state = self.state.borrow();
        let root = state.root(task_id);
        Ok(state.statuses.iter().any(|(id, status)| {
            *status == TaskStatus::Cancelled
                && state.cancel_reasons.get(id).copied().flatten() == Some(TaskCancelReason::User)
                && (*id == root || state.in_lineage(&root, id))
        }))
    }

    fn list_live_in_lineage(&self, task_id: &str) -> Result<Vec<Task>, AppError> {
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
            .map(|(id, _)| state.task(id, ""))
            .collect())
    }

    fn list_tasks(&self, chat_id: &str, limit: f64) -> Result<Vec<Task>, AppError> {
        let state = self.state.borrow();
        // `slice(-limit)`: a limit of nothing takes all.
        let skip = if limit >= 1.0 {
            state.statuses.len().saturating_sub(limit as usize)
        } else {
            0
        };
        Ok(state.statuses[skip..]
            .iter()
            .map(|(id, _)| {
                let mut task = state.task(id, chat_id);
                task.prompt = state.prompts.get(id).cloned().unwrap_or_default();
                task
            })
            .collect())
    }

    fn cancel(&self, task_id: &str, reason: Option<TaskCancelReason>) -> Result<bool, AppError> {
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
        self.state.borrow_mut().resumed.push(task_id.to_owned());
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

/// `LADDER`.
pub(super) fn ladder() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "Sprint A — Foundations",
            "build the foundations, verify compile",
        ),
        ("Sprint B — Orchards", "build the orchards, PlayMode green"),
        (
            "Sprint C — Delivery",
            "integrate, full suite, DELIVERY REPORT",
        ),
    ]
}

/// What `mockResolvedValue` gives for a ladder of titles and prompts: every other field absent.
pub(super) fn planned(milestones: &[(&str, &str)]) -> PlannedLadder {
    PlannedLadder {
        ladder: MilestoneLadder {
            milestones: milestones
                .iter()
                .map(|(title, prompt)| MilestonePlan {
                    title: js(title),
                    prompt: js(prompt),
                    covered_sections: Vec::new(),
                    deliverables: Vec::new(),
                })
                .collect(),
            excluded: Vec::new(),
        },
        uncovered_sections: Vec::new(),
        total_sections: 0.0,
        min_milestones: 0.0,
        max_milestones: 0.0,
    }
}

type Audit = Rc<dyn Fn() -> Result<Vec<JsString>, Error>>;
type Resolve = Rc<dyn Fn(&[JsString]) -> Result<CoverageGaps, Error>>;

/// The planner of `beforeEach`: `planMilestones`, `auditCoverage`, `resolveCoverageGaps`, no
/// `complete`.
pub(super) struct FakePlanner {
    /// `mockResolvedValue(...)` of `planMilestones`.
    pub(super) ladder: RefCell<PlannedLadder>,
    /// `mockResolvedValueOnce` / `mockRejectedValueOnce`, taken first.
    pub(super) plan_once: RefCell<VecDeque<Result<PlannedLadder, Error>>>,
    pub(super) audit: RefCell<Audit>,
    pub(super) audit_once: RefCell<VecDeque<Result<Vec<JsString>, Error>>>,
    pub(super) resolve: RefCell<Resolve>,
    /// The gdd text of each `planMilestones` call.
    pub(super) plan_calls: RefCell<Vec<String>>,
    /// The milestones of each `auditCoverage` call.
    pub(super) audit_calls: RefCell<Vec<Vec<CoverageMilestone>>>,
    /// The requirements of each `resolveCoverageGaps` call.
    pub(super) resolve_calls: RefCell<Vec<Vec<String>>>,
}

impl Default for FakePlanner {
    fn default() -> Self {
        Self {
            ladder: RefCell::new(planned(&ladder())),
            plan_once: RefCell::default(),
            audit: RefCell::new(Rc::new(|| Ok(Vec::new()))),
            audit_once: RefCell::default(),
            resolve: RefCell::new(Rc::new(|open| {
                Ok(CoverageGaps {
                    closed: Vec::new(),
                    open: open.to_vec(),
                    unasked: Vec::new(),
                })
            })),
            plan_calls: RefCell::default(),
            audit_calls: RefCell::default(),
            resolve_calls: RefCell::default(),
        }
    }
}

#[async_trait::async_trait(?Send)]
impl CampaignPlanning for FakePlanner {
    async fn plan_milestones(
        &self,
        gdd_text: &JsString,
        _gdd_path: Option<&JsString>,
        _style_note: Option<&JsString>,
        _scope_gate: Option<ScopeGateMode>,
    ) -> Result<PlannedLadder, Error> {
        self.plan_calls
            .borrow_mut()
            .push(gdd_text.to_string_lossy());
        if let Some(said) = self.plan_once.borrow_mut().pop_front() {
            return said;
        }
        Ok(self.ladder.borrow().clone())
    }

    fn has_complete(&self) -> bool {
        false
    }

    async fn complete(&self, _system: &str, _user: &JsString) -> Result<JsString, Error> {
        Err(Error::new("planner.complete is not a function"))
    }

    async fn resolve_coverage_gaps(
        &self,
        _gdd_text: &JsString,
        requirements: &[JsString],
        _milestones: &[CoverageMilestone],
        _options: Option<&CoverageResolutionOptions>,
    ) -> Result<CoverageGaps, Error> {
        self.resolve_calls
            .borrow_mut()
            .push(requirements.iter().map(JsString::to_string_lossy).collect());
        let resolve = self.resolve.borrow().clone();
        resolve(requirements)
    }

    async fn audit_coverage(
        &self,
        _gdd_text: &JsString,
        milestones: &[CoverageMilestone],
        _options: &CoverageIdentityOptions,
    ) -> Result<Vec<JsString>, Error> {
        self.audit_calls.borrow_mut().push(milestones.to_vec());
        if let Some(said) = self.audit_once.borrow_mut().pop_front() {
            return said;
        }
        let audit = self.audit.borrow().clone();
        audit()
    }
}

/// A file the campaign handed to the chat.
#[derive(Clone, Debug)]
pub(super) struct Attached {
    pub(super) chat_id: String,
    pub(super) attachment: Attachment,
}

type Vision = Rc<dyn Fn() -> Result<String, AppError>>;
type DownFor = Rc<dyn Fn(&str) -> bool>;

/// The variables of the `describe`, and the fakes that read them.
pub(super) struct Ctl {
    pub(super) project_root: String,
    /// Chat and text of every message sent.
    pub(super) messages: RefCell<Vec<(String, String)>>,
    /// Matches: the messenger is down for this text.
    pub(super) messenger_down_for: RefCell<Option<DownFor>>,
    /// Runs inside the send, before the message is kept.
    pub(super) messenger_hook: RefCell<Option<Rc<dyn Fn()>>>,
    pub(super) compile_verdict: RefCell<CompileVerdict>,
    pub(super) vision_chat: RefCell<Option<Vision>>,
    pub(super) player_runs: RefCell<Vec<String>>,
    /// `ok` and the extra fields of the verdict the built player writes; `None`: it writes none.
    pub(super) player_verdict_on_run: RefCell<Option<(bool, Value)>>,
    pub(super) after_player_run: RefCell<Option<Rc<dyn Fn()>>>,
    pub(super) attached: RefCell<Vec<Attached>>,
    pub(super) build_targets_asked: RefCell<Vec<Option<String>>>,
    pub(super) build_verdict: RefCell<PlayerBuildEvidence>,
    /// The NUnit record a settling sprint leaves; `None`: it ran no suite.
    pub(super) run_record: RefCell<Option<Object>>,
}

/// An object of a JSON literal.
pub(super) fn object_of(text: &str) -> Object {
    match &json(text) {
        Value::Object(object) => object.clone(),
        other => panic!("not an object: {other:?}"),
    }
}

impl Ctl {
    fn new(project_root: String) -> Self {
        Self {
            project_root,
            messages: RefCell::default(),
            messenger_down_for: RefCell::default(),
            messenger_hook: RefCell::default(),
            compile_verdict: RefCell::new(CompileVerdict {
                ok: true,
                receipt: None,
                ran: true,
                errors: None,
                detail: None,
                refused: None,
            }),
            vision_chat: RefCell::default(),
            player_runs: RefCell::default(),
            player_verdict_on_run: RefCell::new(Some((true, Value::Object(Object::default())))),
            after_player_run: RefCell::default(),
            attached: RefCell::default(),
            build_targets_asked: RefCell::default(),
            build_verdict: RefCell::new(PlayerBuildEvidence {
                ran: true,
                ok: Some(true),
                target: Some("StandaloneOSX".into()),
                artifact_path: Some("/tmp/Builds/StandaloneOSX/Game.app".into()),
                size_bytes: Some(88_000_000.0),
                duration_ms: Some(120_000.0),
                scenes: Some(2.0),
                ..PlayerBuildEvidence::default()
            }),
            run_record: RefCell::new(Some(object_of(
                r#"{"total":42,"passed":42,"failed":0,"skipped":0,"unfiltered":true}"#,
            ))),
        }
    }

    /// Some message holds this text.
    pub(super) fn told(&self, part: &str) -> bool {
        self.messages
            .borrow()
            .iter()
            .any(|(_, text)| text.contains(part))
    }

    /// `messages.at(-1).text`.
    pub(super) fn last_message(&self) -> String {
        self.messages
            .borrow()
            .last()
            .map(|(_, text)| text.clone())
            .unwrap_or_default()
    }

    /// Every message's text, joined by newlines.
    pub(super) fn all_messages(&self) -> String {
        let texts: Vec<String> = self
            .messages
            .borrow()
            .iter()
            .map(|(_, t)| t.clone())
            .collect();
        texts.join("\n")
    }

    /// `writePlaythroughVerdict(ok, extra)`; the path.
    pub(super) fn write_playthrough_verdict(&self, ok: bool, extra: &Value) -> String {
        let path = format!(
            "{}/Recordings/playthrough/playthrough-verdict.json",
            self.project_root
        );
        let outcome = if ok { "Won" } else { "None" };
        let reasons = if ok {
            "[]"
        } else {
            r#"["session 1 never ended after 60 actions (phases seen: Playing)"]"#
        };
        let body = format!(
            r#"{{"ok":{ok},"reasons":{reasons},"record":{{"scene":"Entry","session":1,"autoStarted":false,"actions":12,"outcome":"{outcome}","reachedOutcome":{ok}}},"frames":{{"count":5,"flat":0,"maxMotionShare":0.3}},"measuredAt":"{}"}}"#,
            iso_now()
        );
        write(&path, &merged(&body, extra));
        path
    }

    /// `writePlayerVerdict(ok, extra, root)`.
    pub(super) fn write_player_verdict(&self, ok: bool, extra: &Value, root: &str) {
        let path = format!("{root}/Recordings/player-playthrough/playthrough-verdict.json");
        let outcome = if ok { "Won" } else { "None" };
        let reasons = if ok {
            "[]"
        } else {
            r#"["session 1 never ended after 60 actions (phases seen: Playing)"]"#
        };
        let body = format!(
            r#"{{"ok":{ok},"reasons":{reasons},"record":{{"medium":"player","scene":"Entry","session":1,"autoStarted":false,"actions":12,"outcome":"{outcome}","reachedOutcome":{ok}}},"frames":{{"count":5,"flat":0,"maxMotionShare":0.3}},"perf":{{"medium":"player","bootSeconds":1.1,"playSeconds":10,"playFrames":600,"avgFps":60,"worstFrameMs":40}},"measuredAt":"{}"}}"#,
            iso_now()
        );
        write(&path, &merged(&body, extra));
    }

    /// The NUnit record as `onTaskCompleted` and `suiteRunner` write it; a `measuredAt` of
    /// `null` leaves the record without a stamp.
    fn write_run_record(&self, root: &str, run_id: Option<&str>) {
        let Some(said) = self.run_record.borrow().clone() else {
            return;
        };
        let mut record = Object::default();
        record.insert("measuredAt", Value::from(iso_now().as_str()));
        for (key, value) in said.iter() {
            record.insert(key.to_string_lossy(), value.clone());
        }
        if let Some(run_id) = run_id {
            record.insert("runId", Value::from(run_id));
        }
        if matches!(record.get("measuredAt"), Some(Value::Null)) {
            record.remove("measuredAt");
        }
        let body = sb_js::json::stringify(&Value::Object(record)).unwrap();
        write(
            &format!("{root}/Recordings/tests/playmode-last.json"),
            &body,
        );
    }
}

/// `{ ...body, ...extra }` as JSON text.
fn merged(body: &str, extra: &Value) -> String {
    let mut object = object_of(body);
    if let Value::Object(extra) = extra {
        for (key, value) in extra.iter() {
            object.insert(key.to_string_lossy(), value.clone());
        }
    }
    sb_js::json::stringify(&Value::Object(object)).unwrap()
}

/// `visionProvider`: answers what the case scripted, or nothing.
struct Eye(Rc<Ctl>);

#[async_trait::async_trait(?Send)]
impl IAIProvider for Eye {
    fn name(&self) -> String {
        "vision".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            vision: true,
            ..ProviderCapabilities::default()
        }
    }

    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let chat = self.0.vision_chat.borrow().clone();
        let text = match chat {
            Some(chat) => chat()?,
            None => String::new(),
        };
        Ok(ProviderResponse {
            text: js(&text),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: None,
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

/// The fixture of `beforeEach`, and the helpers of the `describe`.
pub(super) struct H {
    /// Holds `campaign-mgr-…`.
    pub(super) temp: TempDir,
    pub(super) dir: String,
    pub(super) project_root: String,
    pub(super) db: Db,
    pub(super) storage: Rc<CampaignStorage>,
    pub(super) tasks: Rc<FakeTasks>,
    pub(super) planner: Rc<FakePlanner>,
    pub(super) ctl: Rc<Ctl>,
    pub(super) health: ProviderHealthRegistry,
    pub(super) manager: Rc<CampaignManager>,
    /// `liveManagers`: each is disposed with the fixture.
    live: RefCell<Vec<Rc<CampaignManager>>>,
    /// `repos`: real checkouts a case made.
    pub(super) repos: RefCell<Vec<TempDir>>,
    random: Rc<Cell<u32>>,
}

/// Run one case on a fresh fixture, and take the fixture down as `afterEach` does.
pub(super) fn case<F>(body: F)
where
    F: AsyncFnOnce(&mut H) + 'static,
{
    // A rejection nobody awaits is the case's own business, as under vitest it is a logger's.
    sb_rt::run(async move {
        let mut h = H::new();
        body(&mut h).await;
        h.take_down().await;
    })
    .unwrap();
}

impl H {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let dir = temp.path().to_string();
        let project_root = format!("{dir}/project");
        write(
            &format!("{project_root}/docs/Game_GDD.md"),
            "# Test GDD\n\nUnlock table: ...",
        );
        let ctl = Rc::new(Ctl::new(project_root.clone()));
        ctl.write_playthrough_verdict(true, &Value::Null);
        let db = Db::spawn().unwrap();
        let storage = Rc::new(
            CampaignStorage::new(
                db.clone(),
                &format!("{dir}/campaigns.db"),
                CampaignStorageOptions::default(),
            )
            .unwrap(),
        );
        let tasks = FakeTasks::settling_in(&ctl);
        let planner = Rc::new(FakePlanner::default());
        let health =
            ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
        let random = Rc::new(Cell::new(7));
        let parts = Parts {
            dir: &dir,
            project_root: &project_root,
            db: &db,
            storage: &storage,
            tasks: &tasks,
            planner: &planner,
            ctl: &ctl,
            health: &health,
            random: &random,
        };
        let manager = CampaignManager::new(options(&parts));
        manager.attach_events();
        Self {
            live: RefCell::new(vec![manager.clone()]),
            temp,
            dir,
            project_root,
            db,
            storage,
            tasks,
            planner,
            ctl,
            health,
            manager,
            repos: RefCell::default(),
            random,
        }
    }

    /// The options of `beforeEach`, for a case that builds a manager of its own.
    pub(super) fn options(&self) -> CampaignManagerOptions {
        options(&Parts {
            dir: &self.dir,
            project_root: &self.project_root,
            db: &self.db,
            storage: &self.storage,
            tasks: &self.tasks,
            planner: &self.planner,
            ctl: &self.ctl,
            health: &self.health,
            random: &self.random,
        })
    }

    /// `new CampaignManager(...)`: not attached to the events; disposed with the fixture.
    pub(super) fn new_manager(
        &self,
        change: impl FnOnce(&mut CampaignManagerOptions),
    ) -> Rc<CampaignManager> {
        let mut options = self.options();
        change(&mut options);
        let manager = CampaignManager::new(options);
        self.live.borrow_mut().push(manager.clone());
        manager
    }

    /// `storage.close(); storage = new CampaignStorage(join(dir, name))`.
    pub(super) fn fresh_storage(&mut self, name: &str) {
        self.storage.close().unwrap();
        self.storage = Rc::new(
            CampaignStorage::new(
                self.db.clone(),
                &format!("{}/{name}", self.dir),
                CampaignStorageOptions::default(),
            )
            .unwrap(),
        );
    }

    async fn take_down(&self) {
        let live = std::mem::take(&mut *self.live.borrow_mut());
        for manager in live {
            manager.dispose().unwrap().await;
        }
        self.storage.close().unwrap();
    }

    pub(super) fn ctx(&self) -> CampaignContext {
        CampaignContext {
            chat_id: "cli-local".into(),
            channel_type: "cli".into(),
            user_id: "u1".into(),
            conversation_id: None,
        }
    }

    /// `manager.startFromGdd(ctx, text, "docs/Game_GDD.md")`.
    pub(super) fn start_gdd(&self, text: &str) -> CampaignCell {
        self.manager
            .start_from_gdd(&self.ctx(), &js(text), Some("docs/Game_GDD.md"))
            .unwrap()
    }

    pub(super) fn start_idea(&self, text: &str) -> CampaignCell {
        self.manager
            .start_from_idea(&self.ctx(), &js(text))
            .unwrap()
    }

    pub(super) fn id(&self, campaign: &CampaignCell) -> String {
        campaign.with(|c| c.id.clone())
    }

    /// `storage.get(id)!`.
    pub(super) fn stored(&self, id: &str) -> StoredCampaign {
        self.storage.get(id).unwrap().unwrap()
    }

    pub(super) fn save(&self, campaign: &StoredCampaign) {
        self.storage.save(campaign).unwrap();
    }

    pub(super) async fn submitted(&self, n: usize) {
        wait_for(&format!("{n} submissions"), || self.tasks.submitted() == n).await;
    }

    pub(super) async fn state(&self, id: &str, state: CampaignState) {
        wait_for(&format!("state {}", state.as_str()), || {
            self.stored(id).state == state
        })
        .await;
    }

    pub(super) fn path(&self, relative: &str) -> String {
        format!("{}/{relative}", self.project_root)
    }

    pub(super) fn write_project(&self, relative: &str, body: &str) {
        write(&self.path(relative), body);
    }

    pub(super) fn project_path(&self) -> PathBuf {
        PathBuf::from(&self.project_root)
    }

    /// `settleMilestone(result, explicitTaskId?)`.
    pub(super) fn settle(&self, result: &str) {
        let task_id = format!("task_{}", self.tasks.submitted());
        self.settle_task(result, &task_id);
    }

    pub(super) fn settle_task(&self, result: &str, task_id: &str) {
        self.tasks.set_verification(
            task_id,
            TaskTestVerdict {
                tests_green: Some(true),
                detail: js("All 42 tests passed (unfiltered — the whole PlayMode suite)"),
                unfiltered: Some(true),
                failed_tests: None,
                failed_tests_omitted: None,
                asset_sourcing_blind: None,
                run_integrity: None,
            },
        );
        self.tasks.emit("task:completed", task_id, Some(result));
    }

    /// `failUntilStopped(campaignId, reason)`.
    pub(super) async fn fail_until_stopped(&self, campaign_id: &str, reason: &str) {
        for _ in 0..12 {
            let current = self.stored(campaign_id);
            if (current.state == CampaignState::Failed && current.auto_revive_at.is_none())
                || current.state == CampaignState::Done
            {
                return;
            }
            let submitted = self.tasks.submitted();
            self.tasks
                .emit("task:failed", &format!("task_{submitted}"), Some(reason));
            wait_for("the next attempt or the stop", || {
                let after = self.stored(campaign_id);
                (after.state == CampaignState::Failed && after.auto_revive_at.is_none())
                    || self.tasks.submitted() > submitted
            })
            .await;
        }
        panic!("campaign {campaign_id} never stopped after 12 failed rounds");
    }
}

struct Parts<'a> {
    dir: &'a str,
    project_root: &'a str,
    db: &'a Db,
    storage: &'a Rc<CampaignStorage>,
    tasks: &'a Rc<FakeTasks>,
    planner: &'a Rc<FakePlanner>,
    ctl: &'a Rc<Ctl>,
    health: &'a ProviderHealthRegistry,
    random: &'a Rc<Cell<u32>>,
}

fn options(parts: &Parts<'_>) -> CampaignManagerOptions {
    let ctl = parts.ctl.clone();
    let messenger: CampaignMessenger = Rc::new(move |chat_id, text| {
        let ctl = ctl.clone();
        Box::pin(async move {
            let text = text.to_string_lossy();
            let down = ctl.messenger_down_for.borrow().clone();
            if down.is_some_and(|down| down(&text)) {
                return Err(AppError::new("messenger unavailable"));
            }
            let hook = ctl.messenger_hook.borrow().clone();
            if let Some(hook) = hook {
                hook();
            }
            ctl.messages.borrow_mut().push((chat_id, text));
            Ok(())
        })
    });
    let state = parts.random.clone();
    let env = [("HOME".to_owned(), parts.dir.to_owned())]
        .into_iter()
        .collect();
    let compile = parts.ctl.clone();
    let build = parts.ctl.clone();
    let suite = parts.ctl.clone();
    let player = parts.ctl.clone();
    let attach = parts.ctl.clone();
    CampaignManagerOptions {
        storage: parts.storage.clone(),
        planner: parts.planner.clone(),
        implementation_revive_delay_ms: Some(10.0),
        vision_provider: Some(VisionProvider {
            provider: Rc::new(Eye(parts.ctl.clone())),
            name: "vision".into(),
        }),
        task_manager: parts.tasks.clone(),
        messenger,
        project_root: parts.project_root.to_owned(),
        verify_compile: Some(Rc::new(move |_, _| {
            let verdict = compile.compile_verdict.borrow().clone();
            Box::pin(async move { Ok(verdict) })
        })),
        receipts_expected: None,
        build_player: Some(Rc::new(move |_, target, _| {
            build.build_targets_asked.borrow_mut().push(target);
            let verdict = build.build_verdict.borrow().clone();
            Box::pin(async move { Ok(verdict) })
        })),
        run_playmode_suite: Some(Rc::new(move |root, run_id| {
            let ctl = suite.clone();
            Box::pin(async move {
                ctl.write_run_record(&root, Some(&run_id));
                Ok(None::<RunAnswer>)
            })
        })),
        delivery_resume_delay_ms: None,
        run_player: Some(Rc::new(move |root, artifact, _, _| {
            let ctl = player.clone();
            Box::pin(async move {
                ctl.player_runs
                    .borrow_mut()
                    .push(artifact.to_string_lossy());
                let verdict = ctl.player_verdict_on_run.borrow().clone();
                if let Some((ok, extra)) = verdict {
                    ctl.write_player_verdict(ok, &extra, &root);
                }
                let after = ctl.after_player_run.borrow().clone();
                if let Some(after) = after {
                    after();
                }
                Ok(None)
            })
        })),
        device_installer: None,
        attach: Some(Rc::new(move |chat_id, attachment| {
            attach.attached.borrow_mut().push(Attached {
                chat_id,
                attachment,
            });
            Box::pin(async { Ok(()) })
        })),
        independent_reviewer: None,
        max_milestone_attempts: None,
        max_draft_attempts: None,
        approval_timeout_ms: None,
        retry_adoption_grace_ms: Some(10.0),
        completed_settle_delay_ms: Some(0.0),
        milestone_time_box_ms: Some(60.0 * 60_000.0),
        project_lock_timeout_ms: None,
        style_analysis: None,
        acceptance_author: None,
        run_acceptance_suite: None,
        scope_gate_mode: None,
        max_requirement_rows: None,
        health: parts.health.clone(),
        env,
        db: parts.db.clone(),
        random: Rc::new(move || {
            state.set(state.get().wrapping_add(0x6d2b_79f5));
            let s = state.get();
            let mut t = (s ^ (s >> 15)).wrapping_mul(s | 1);
            t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
            f64::from(t ^ (t >> 14)) / 4_294_967_296.0
        }),
    }
}
