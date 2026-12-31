//! The helpers of `src/campaign/campaign-manager.test.ts`: its task manager fake, the fixture
//! its `beforeEach` builds, and the planner its mocks make.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant, SystemTime};

use sb_acceptance::campaign::campaign_storage::{
    CampaignStorage, CampaignStorageOptions, StoredCampaign,
};
use sb_acceptance::campaign::model::{
    AttemptEvidence, Campaign, CampaignMilestone, CampaignState, DeliveryState, GateBudgets,
    MilestoneSpec, MilestoneStatus,
};
use sb_acceptance::campaign::types::{
    MilestoneLadder, MilestonePlan, PlannedLadder, PlayerBuildEvidence,
};
use sb_config::config::scope_gate_mode::ScopeGateMode;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::channels::channel_messages_interface::{
    Attachment, AttachmentType, ChannelType, IncomingMessage,
};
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

use crate::Error;
use crate::campaign::campaign_manager::commands::CampaignContext;
use crate::campaign::campaign_manager::manager::{
    Attach, BuildPlayer, CampaignManager, CampaignManagerOptions, PlayerFailure, RunPlayer,
    RunPlaymodeSuite, VerifyCompile, VisionProvider,
};
use crate::campaign::campaign_manager::planning::CampaignPlanning;
use crate::campaign::campaign_manager::scope_service::CompileVerdict;
use crate::campaign::campaign_manager::tasks::{CampaignTasks, SettleListener};
use crate::campaign::campaign_manager::{CampaignCell, CampaignMessenger};
use crate::campaign::campaign_planner::{
    CoverageGaps, CoverageIdentityOptions, CoverageMilestone, CoverageResolutionOptions,
};

pub(super) const HOUR: f64 = 60.0 * 60_000.0;

pub(super) fn now() -> f64 {
    sb_rt::date_now()
}

pub(super) fn iso(at: f64) -> String {
    sb_js::date::to_iso_string(at).unwrap()
}

pub(super) fn js(text: &str) -> JsString {
    JsString::from(text)
}

pub(super) fn text(value: &JsString) -> String {
    value.to_string_lossy()
}

pub(super) fn parse(json: &str) -> Value {
    sb_js::json::parse(json).unwrap()
}

/// `join(...)`.
pub(super) fn join(parts: &[&str]) -> String {
    parts.join("/")
}

pub(super) fn mkdirs(path: &str) {
    std::fs::create_dir_all(path).unwrap();
}

pub(super) fn write(path: &str, body: &str) {
    std::fs::write(path, body).unwrap();
}

pub(super) fn read(path: &str) -> String {
    std::fs::read_to_string(path).unwrap()
}

pub(super) fn exists(path: &str) -> bool {
    std::path::Path::new(path).exists()
}

pub(super) fn remove_tree(path: &str) {
    let found = std::fs::symlink_metadata(path);
    match found {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path).unwrap(),
        Ok(_) => std::fs::remove_file(path).unwrap(),
        Err(_) => {}
    }
}

pub(super) fn symlink(target: &str, link: &str) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

/// `utimesSync(path, at, at)`.
pub(super) fn set_mtime(path: &str, at_ms: f64) {
    let at = SystemTime::UNIX_EPOCH + Duration::from_millis(at_ms as u64);
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_times(std::fs::FileTimes::new().set_accessed(at).set_modified(at))
        .unwrap();
}

/// `vi.waitFor`: a state is waited for, up to a minute.
pub(super) async fn wait_for(what: &str, mut holds: impl FnMut() -> bool) {
    let started = Instant::now();
    while !holds() {
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "waited a minute for: {what}"
        );
        sb_rt::sleep(2.0).await;
    }
}

macro_rules! wait {
    ($cond:expr) => {
        $crate::campaign::campaign_manager::tests_camt2::support::wait_for(
            stringify!($cond),
            || $cond,
        )
        .await
    };
}
pub(super) use wait;

pub(super) async fn sleep(ms: f64) {
    sb_rt::sleep(ms).await;
}

/// `execFileSync(program, args)`: the output, and a panic on failure.
pub(super) fn exec(program: &str, args: &[&str]) -> String {
    let out = std::process::Command::new(program)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{program} {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

pub(super) fn git(root: &str, args: &[&str]) -> String {
    let mut all = vec!["-C", root];
    all.extend_from_slice(args);
    exec("git", &all)
}

/// `git init`, an identity, everything committed; the commit.
pub(super) fn commit_all(root: &str, message: &str) -> String {
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "t@t"]);
    git(root, &["config", "user.name", "t"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", message]);
    git(root, &["rev-parse", "HEAD"]).trim().to_owned()
}

// ---- the task manager --------------------------------------------------------------------

#[derive(Default)]
struct TaskState {
    submitted: Vec<(String, JsString)>,
    resumed: Vec<String>,
    counter: usize,
    /// The keys of `statuses`, in insertion order.
    order: Vec<String>,
    statuses: HashMap<String, TaskStatus>,
    /// `child, parent`, in insertion order.
    parents: Vec<(String, String)>,
    results: HashMap<String, JsString>,
    prompts: HashMap<String, JsString>,
    created_ats: HashMap<String, f64>,
    verifications: HashMap<String, TaskTestVerdict>,
    cancelled: Vec<String>,
    cancel_reasons: HashMap<String, Option<TaskCancelReason>>,
    /// Every `getStatus` asked for, while a case records them.
    asked: Option<Vec<String>>,
}

impl TaskState {
    fn parent(&self, id: &str) -> Option<String> {
        self.parents
            .iter()
            .find(|(child, _)| child == id)
            .map(|(_, parent)| parent.clone())
    }

    fn set_status(&mut self, id: &str, status: TaskStatus) {
        if !self.statuses.contains_key(id) {
            self.order.push(id.to_owned());
        }
        self.statuses.insert(id.to_owned(), status);
    }

    fn set_parent(&mut self, child: &str, parent: &str) {
        self.parents.push((child.to_owned(), parent.to_owned()));
    }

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
}

/// One `on`: its id, the event and the listener.
type Listening = (u64, &'static str, Rc<SettleListener>);

/// `FakeTaskManager`.
pub(super) struct FakeTasks {
    state: RefCell<TaskState>,
    listeners: RefCell<Vec<Listening>>,
    next_listener: Cell<u64>,
    /// `onTaskCompleted`.
    completed: Weak<Fx>,
}

fn blank_task(id: &str, chat_id: &str) -> Task {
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
        status: TaskStatus::Executing,
        prompt: JsString::new(),
        result: None,
        verification: None,
        error: None,
        progress: Vec::new(),
        created_at: now(),
        updated_at: now(),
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

impl FakeTasks {
    fn new(completed: Weak<Fx>) -> Rc<Self> {
        Rc::new(Self {
            state: RefCell::default(),
            listeners: RefCell::default(),
            next_listener: Cell::new(0),
            completed,
        })
    }

    pub(super) fn submitted_len(&self) -> usize {
        self.state.borrow().submitted.len()
    }

    /// `submitted[i].prompt`.
    pub(super) fn prompt_at(&self, i: usize) -> String {
        text(&self.state.borrow().submitted[i].1)
    }

    pub(super) fn last_prompt(&self) -> String {
        text(&self.state.borrow().submitted.last().unwrap().1)
    }

    pub(super) fn prompts_holding(&self, part: &str) -> usize {
        let state = self.state.borrow();
        state
            .submitted
            .iter()
            .filter(|(_, prompt)| text(prompt).contains(part))
            .count()
    }

    pub(super) fn cancelled(&self) -> Vec<String> {
        self.state.borrow().cancelled.clone()
    }

    pub(super) fn cancel_reason(&self, id: &str) -> Option<TaskCancelReason> {
        self.state
            .borrow()
            .cancel_reasons
            .get(id)
            .copied()
            .flatten()
    }

    pub(super) fn parent_of(&self, id: &str) -> Option<String> {
        self.state.borrow().parent(id)
    }

    pub(super) fn set_verification(&self, id: &str, detail: &str, unfiltered: bool) {
        self.state.borrow_mut().verifications.insert(
            id.to_owned(),
            TaskTestVerdict {
                tests_green: Some(true),
                detail: js(detail),
                unfiltered: Some(unfiltered),
                failed_tests: None,
                failed_tests_omitted: None,
                asset_sourcing_blind: None,
                run_integrity: None,
            },
        );
    }

    pub(super) fn set_prompt(&self, id: &str, prompt: &str) {
        let mut state = self.state.borrow_mut();
        state.prompts.insert(id.to_owned(), js(prompt));
    }

    pub(super) fn mark_terminal(&self, id: &str, status: TaskStatus) {
        self.state.borrow_mut().set_status(id, status);
    }

    pub(super) fn add_retry(&self, parent: &str, status: TaskStatus) -> String {
        let mut state = self.state.borrow_mut();
        state.counter += 1;
        let id = format!("task_{}", state.counter);
        state.set_status(&id, status);
        state.set_parent(&id, parent);
        if let Some(inherited) = state.prompts.get(parent).cloned() {
            state.prompts.insert(id.clone(), inherited);
        }
        id
    }

    pub(super) fn record_asked(&self) {
        self.state.borrow_mut().asked = Some(Vec::new());
    }

    pub(super) fn asked(&self) -> Vec<String> {
        self.state.borrow_mut().asked.take().unwrap_or_default()
    }

    /// `tasks.emit(event, id, output)`.
    pub(super) fn emit(&self, event: &str, id: &str, output: &str) {
        let status = match event {
            "task:failed" => TaskStatus::Failed,
            "task:blocked" => TaskStatus::Blocked,
            "task:cancelled" => TaskStatus::Cancelled,
            _ => TaskStatus::Completed,
        };
        self.state.borrow_mut().set_status(id, status);
        if status == TaskStatus::Completed {
            self.state
                .borrow_mut()
                .results
                .insert(id.to_owned(), js(output));
            if let Some(fx) = self.completed.upgrade() {
                fx.on_task_completed();
            }
        }
        let listeners: Vec<Rc<SettleListener>> = self
            .listeners
            .borrow()
            .iter()
            .filter(|(_, e, _)| *e == event)
            .map(|(.., l)| l.clone())
            .collect();
        for listener in listeners {
            listener(id, &js(output)).unwrap();
        }
    }

    pub(super) fn cancel_task(&self, id: &str, reason: Option<TaskCancelReason>) {
        let mut state = self.state.borrow_mut();
        let current = state.statuses.get(id).copied();
        let terminal = matches!(
            current,
            Some(TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Cancelled)
        );
        if terminal {
            if current == Some(TaskStatus::Cancelled)
                && state.cancel_reasons.get(id) == Some(&Some(TaskCancelReason::Superseded))
                && reason == Some(TaskCancelReason::User)
            {
                state.cancel_reasons.insert(id.to_owned(), reason);
                state.cancelled.push(id.to_owned());
            }
            return;
        }
        state.cancelled.push(id.to_owned());
        state.cancel_reasons.insert(id.to_owned(), reason);
        state.set_status(id, TaskStatus::Cancelled);
    }

    fn status_of(&self, id: &str) -> Option<Task> {
        let state = self.state.borrow();
        let status = *state.statuses.get(id)?;
        let mut task = blank_task(id, "");
        task.status = status;
        task.result = state.results.get(id).cloned();
        if let Some(created) = state.created_ats.get(id) {
            task.created_at = *created;
        }
        task.verification = state.verifications.get(id).cloned();
        task.parent_id = state.parent(id);
        task.cancel_reason = state.cancel_reasons.get(id).copied().flatten();
        Some(task)
    }

    pub(super) fn submit_retry(&self, chat_id: &str, prompt: &str, parent: &str) -> String {
        let options = SubmitOptions {
            parent_id: Some(parent.to_owned()),
            ..SubmitOptions::default()
        };
        self.submit(chat_id, "cli", &js(prompt), options)
            .unwrap()
            .id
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
        state.counter += 1;
        let id = format!("task_{}", state.counter);
        state.submitted.push((chat_id.to_owned(), prompt.clone()));
        state.prompts.insert(id.clone(), prompt.clone());
        state.set_status(&id, TaskStatus::Executing);
        state.created_ats.insert(id.clone(), now());
        if let Some(parent) = options.parent_id.as_deref().filter(|p| !p.is_empty()) {
            state.set_parent(&id, parent);
        }
        Ok(blank_task(&id, chat_id))
    }

    fn get_status(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        if let Some(asked) = self.state.borrow_mut().asked.as_mut() {
            asked.push(task_id.to_owned());
        }
        Ok(self.status_of(task_id))
    }

    fn find_latest_lineage_task(&self, root_id: &str) -> Result<Option<Task>, AppError> {
        let latest = {
            let state = self.state.borrow();
            let mut latest = root_id.to_owned();
            for (child, parent) in &state.parents {
                if state.in_lineage(root_id, parent) || parent == root_id {
                    latest.clone_from(child);
                }
            }
            latest
        };
        self.get_status(&latest)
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
        Ok(state.order.iter().any(|id| {
            state.statuses.get(id) == Some(&TaskStatus::Cancelled)
                && state.cancel_reasons.get(id) == Some(&Some(TaskCancelReason::User))
                && (*id == root || state.in_lineage(&root, id))
        }))
    }

    fn list_live_in_lineage(&self, task_id: &str) -> Result<Vec<Task>, AppError> {
        let live: Vec<String> = {
            let state = self.state.borrow();
            let root = state.root(task_id);
            state
                .order
                .iter()
                .filter(|id| {
                    !matches!(
                        state.statuses.get(*id),
                        Some(TaskStatus::Completed | TaskStatus::Cancelled | TaskStatus::Failed)
                    )
                })
                .filter(|id| **id == root || state.in_lineage(&root, id))
                .cloned()
                .collect()
        };
        Ok(live.iter().map(|id| blank_task(id, "")).collect())
    }

    fn list_tasks(&self, chat_id: &str, limit: f64) -> Result<Vec<Task>, AppError> {
        let state = self.state.borrow();
        let from = state.order.len().saturating_sub(limit as usize);
        Ok(state.order[from..]
            .iter()
            .map(|id| {
                let mut task = blank_task(id, chat_id);
                task.status = state.statuses[id];
                task.prompt = state.prompts.get(id).cloned().unwrap_or_default();
                task
            })
            .collect())
    }

    fn cancel(&self, task_id: &str, reason: Option<TaskCancelReason>) -> Result<bool, AppError> {
        self.cancel_task(task_id, reason);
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

    fn retry_task(&self, _task_id: &str) -> Result<Option<Task>, AppError> {
        Err(AppError::new(
            "this.taskManager.retryTask is not a function",
        ))
    }

    fn prior_progress_summary(&self, _task_id: &str) -> Result<JsString, AppError> {
        Ok(JsString::new())
    }

    fn on(&self, event: &'static str, listener: SettleListener) -> u64 {
        let id = self.next_listener.get() + 1;
        self.next_listener.set(id);
        self.listeners
            .borrow_mut()
            .push((id, event, Rc::new(listener)));
        id
    }

    fn off(&self, event: &'static str, id: u64) {
        self.listeners
            .borrow_mut()
            .retain(|(at, e, _)| !(*at == id && *e == event));
    }
}

// ---- the planner -------------------------------------------------------------------------

type Audit = Result<Vec<String>, String>;
type Resolve = dyn Fn(&[String]) -> CoverageGaps;

/// What the cases' `vi.fn` planners answer. `planMilestones` always answers `LADDER`.
#[derive(Default)]
pub(super) struct Planner {
    /// `mockResolvedValueOnce`, before the standing answer.
    once: RefCell<VecDeque<Audit>>,
    audit: RefCell<Option<Audit>>,
    /// Absent: a planner the case gave no `resolveCoverageGaps`.
    resolve: RefCell<Option<Rc<Resolve>>>,
}

pub(super) fn gaps(closed: &[String], open: &[String], unasked: &[String]) -> CoverageGaps {
    let all = |list: &[String]| list.iter().map(|t| js(t)).collect();
    CoverageGaps {
        closed: all(closed),
        open: all(open),
        unasked: all(unasked),
    }
}

fn owned(list: &[&str]) -> Vec<String> {
    list.iter().map(|t| (*t).to_owned()).collect()
}

impl Planner {
    /// `{ planMilestones, auditCoverage: [] }`.
    pub(super) fn new() -> Rc<Self> {
        let planner = Self::default();
        *planner.audit.borrow_mut() = Some(Ok(Vec::new()));
        Rc::new(planner)
    }

    pub(super) fn audits(self: Rc<Self>, list: &[&str]) -> Rc<Self> {
        *self.audit.borrow_mut() = Some(Ok(owned(list)));
        self
    }

    pub(super) fn audit_fails(self: Rc<Self>, message: &str) -> Rc<Self> {
        *self.audit.borrow_mut() = Some(Err(message.to_owned()));
        self
    }

    pub(super) fn audits_once(self: Rc<Self>, list: &[&str]) -> Rc<Self> {
        self.once.borrow_mut().push_back(Ok(owned(list)));
        self
    }

    pub(super) fn resolves(
        self: Rc<Self>,
        answer: impl Fn(&[String]) -> CoverageGaps + 'static,
    ) -> Rc<Self> {
        self.set_resolve(answer);
        self
    }

    /// `planner.resolveCoverageGaps = vi.fn(...)`.
    pub(super) fn set_resolve(&self, answer: impl Fn(&[String]) -> CoverageGaps + 'static) {
        *self.resolve.borrow_mut() = Some(Rc::new(answer));
    }

    /// `(_gdd, reqs) => ({ closed: [], open: [...reqs] })`.
    pub(super) fn all_open(self: Rc<Self>) -> Rc<Self> {
        self.resolves(|reqs| gaps(&[], reqs, &[]))
    }
}

pub(super) fn ladder() -> PlannedLadder {
    let milestone = |title: &str, prompt: &str| MilestonePlan {
        title: js(title),
        prompt: js(prompt),
        covered_sections: Vec::new(),
        deliverables: Vec::new(),
    };
    PlannedLadder {
        ladder: MilestoneLadder {
            milestones: vec![
                milestone(
                    "Sprint A — Foundations",
                    "build the foundations, verify compile",
                ),
                milestone("Sprint B — Orchards", "build the orchards, PlayMode green"),
                milestone(
                    "Sprint C — Delivery",
                    "integrate, full suite, DELIVERY REPORT",
                ),
            ],
            excluded: Vec::new(),
        },
        uncovered_sections: Vec::new(),
        total_sections: 0.0,
        min_milestones: 3.0,
        max_milestones: 3.0,
    }
}

#[async_trait::async_trait(?Send)]
impl CampaignPlanning for Planner {
    async fn plan_milestones(
        &self,
        _gdd_text: &JsString,
        _gdd_path: Option<&JsString>,
        _style_note: Option<&JsString>,
        _scope_gate: Option<ScopeGateMode>,
    ) -> Result<PlannedLadder, Error> {
        Ok(ladder())
    }

    fn has_complete(&self) -> bool {
        false
    }

    async fn complete(&self, _system: &str, _user: &JsString) -> Result<JsString, Error> {
        Err(Error::new("this.planner.complete is not a function"))
    }

    async fn resolve_coverage_gaps(
        &self,
        _gdd_text: &JsString,
        requirements: &[JsString],
        _milestones: &[CoverageMilestone],
        _options: Option<&CoverageResolutionOptions>,
    ) -> Result<CoverageGaps, Error> {
        let answer = self.resolve.borrow().clone();
        let Some(answer) = answer else {
            return Err(Error::new(
                "this.planner.resolveCoverageGaps is not a function",
            ));
        };
        let asked: Vec<String> = requirements.iter().map(text).collect();
        Ok(answer(&asked))
    }

    async fn audit_coverage(
        &self,
        _gdd_text: &JsString,
        _milestones: &[CoverageMilestone],
        _options: &CoverageIdentityOptions,
    ) -> Result<Vec<JsString>, Error> {
        let answer = self.once.borrow_mut().pop_front();
        match answer.or_else(|| self.audit.borrow().clone()) {
            Some(Ok(list)) => Ok(list.iter().map(|t| js(t)).collect()),
            Some(Err(message)) => Err(Error::new(message)),
            None => Err(Error::new("this.planner.auditCoverage is not a function")),
        }
    }
}

// ---- the fixture -------------------------------------------------------------------------

struct Vision;

#[async_trait::async_trait(?Send)]
impl IAIProvider for Vision {
    fn name(&self) -> String {
        "vision".into()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            vision: true,
            ..ProviderCapabilities::default()
        }
    }

    async fn chat(
        &self,
        _system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        Ok(ProviderResponse {
            text: JsString::new(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: None,
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

type Hook = Rc<dyn Fn()>;

/// The verdict a player run writes: `ok` and the members laid over it.
type NextVerdict = (bool, Vec<(String, Value)>);

/// The variables of the `describe` block.
pub(super) struct Fx {
    pub(super) dir: TempDir,
    /// `projectRoot`.
    pub(super) root: String,
    pub(super) db: Db,
    this: Weak<Fx>,
    storage: RefCell<Rc<CampaignStorage>>,
    tasks: RefCell<Rc<FakeTasks>>,
    /// `chatId, text`.
    pub(super) messages: RefCell<Vec<(String, String)>>,
    pub(super) messenger_down_for: RefCell<Option<String>>,
    pub(super) messenger_hook: RefCell<Option<Hook>>,
    pub(super) compile_verdict: RefCell<CompileVerdict>,
    pub(super) build_targets_asked: RefCell<Vec<Option<String>>>,
    pub(super) build_verdict: RefCell<PlayerBuildEvidence>,
    pub(super) player_runs: RefCell<Vec<String>>,
    pub(super) player_verdict_on_run: RefCell<Option<NextVerdict>>,
    pub(super) after_player_run: RefCell<Option<Hook>>,
    /// `runRecordOnSettle`, a JSON object.
    pub(super) run_record_on_settle: RefCell<Option<String>>,
    /// `manager`.
    manager: RefCell<Option<Rc<CampaignManager>>>,
    /// The planner of the manager the fixture built.
    pub(super) planner: Rc<Planner>,
    live: RefCell<Vec<Rc<CampaignManager>>>,
    random: Cell<u32>,
}

pub(super) fn ctx(chat_id: &str) -> CampaignContext {
    CampaignContext {
        chat_id: chat_id.to_owned(),
        channel_type: "cli".into(),
        user_id: "u1".into(),
        conversation_id: None,
    }
}

fn open_storage(db: &Db, path: &str) -> Rc<CampaignStorage> {
    Rc::new(CampaignStorage::new(db.clone(), path, CampaignStorageOptions::default()).unwrap())
}

/// Run one case on a fresh fixture, then dispose what it built.
pub(super) fn case<F, Fut>(body: F)
where
    F: FnOnce(Rc<Fx>) -> Fut + 'static,
    Fut: Future<Output = ()>,
{
    sb_rt::run(async move {
        let fx = Fx::new();
        body(fx.clone()).await;
        let live = std::mem::take(&mut *fx.live.borrow_mut());
        for manager in live {
            manager.dispose().unwrap().await;
        }
    })
    .unwrap();
}

impl Fx {
    fn new() -> Rc<Self> {
        let dir = TempDir::new().unwrap();
        let root = join(&[&dir.path(), "project"]);
        mkdirs(&join(&[&root, "docs"]));
        write(
            &join(&[&root, "docs", "Game_GDD.md"]),
            "# Test GDD\n\nUnlock table: ...",
        );
        let db = Db::spawn().unwrap();
        let storage = open_storage(&db, &join(&[&dir.path(), "campaigns.db"]));
        let planner = Planner::new().all_open();
        let fx = Rc::new_cyclic(|this: &Weak<Fx>| Fx {
            dir,
            root,
            db,
            this: this.clone(),
            storage: RefCell::new(storage),
            tasks: RefCell::new(FakeTasks::new(this.clone())),
            messages: RefCell::default(),
            messenger_down_for: RefCell::default(),
            messenger_hook: RefCell::default(),
            compile_verdict: RefCell::new(CompileVerdict {
                ok: true,
                ran: true,
                errors: None,
                detail: None,
                receipt: None,
                refused: None,
            }),
            build_targets_asked: RefCell::default(),
            build_verdict: RefCell::new(PlayerBuildEvidence {
                ran: true,
                ok: Some(true),
                target: Some(js("StandaloneOSX")),
                artifact_path: Some(js("/tmp/Builds/StandaloneOSX/Game.app")),
                size_bytes: Some(88_000_000.0),
                duration_ms: Some(120_000.0),
                scenes: Some(2.0),
                ..PlayerBuildEvidence::default()
            }),
            player_runs: RefCell::default(),
            player_verdict_on_run: RefCell::new(Some((true, Vec::new()))),
            after_player_run: RefCell::default(),
            run_record_on_settle: RefCell::new(Some(
                r#"{"total":42,"passed":42,"failed":0,"skipped":0,"unfiltered":true}"#.into(),
            )),
            manager: RefCell::new(None),
            planner,
            live: RefCell::default(),
            random: Cell::new(7),
        });
        fx.write_playthrough_verdict(true, &[]);
        let mut options = fx.gated_options(fx.planner.clone());
        options.vision_provider = Some(VisionProvider {
            provider: Rc::new(Vision),
            name: "vision".into(),
        });
        let attach: Attach = Rc::new(|_, _: Attachment| Box::pin(async { Ok(()) }));
        options.attach = Some(attach);
        options.implementation_revive_delay_ms = Some(10.0);
        let manager = fx.build(options);
        manager.attach_events();
        *fx.manager.borrow_mut() = Some(manager);
        fx
    }

    fn rc(&self) -> Rc<Fx> {
        self.this.upgrade().unwrap()
    }

    pub(super) fn storage(&self) -> Rc<CampaignStorage> {
        self.storage.borrow().clone()
    }

    pub(super) fn tasks(&self) -> Rc<FakeTasks> {
        self.tasks.borrow().clone()
    }

    pub(super) fn manager(&self) -> Rc<CampaignManager> {
        self.manager.borrow().clone().unwrap()
    }

    pub(super) fn set_manager(&self, manager: Rc<CampaignManager>) {
        *self.manager.borrow_mut() = Some(manager);
    }

    pub(super) fn path(&self, parts: &[&str]) -> String {
        let mut all = vec![self.root.as_str()];
        all.extend_from_slice(parts);
        join(&all)
    }

    /// `tasks = new FakeTaskManager(); storage.close(); storage = new CampaignStorage(...)`.
    pub(super) fn fresh(&self, database: &str) {
        *self.tasks.borrow_mut() = FakeTasks::new(self.this.clone());
        self.storage().close().unwrap();
        let path = join(&[&self.dir.path(), database]);
        *self.storage.borrow_mut() = open_storage(&self.db, &path);
    }

    /// `new CampaignManager({ storage, planner, taskManager, messenger, projectRoot })`; the
    /// messenger records and nothing else.
    pub(super) fn options(&self, planner: Rc<Planner>) -> CampaignManagerOptions {
        self.options_at(planner, &self.root)
    }

    pub(super) fn options_at(&self, planner: Rc<Planner>, root: &str) -> CampaignManagerOptions {
        let fx = self.rc();
        let messenger: CampaignMessenger = Rc::new(move |chat_id, markdown| {
            let fx = fx.clone();
            Box::pin(async move {
                let said = text(&markdown);
                if fx
                    .messenger_down_for
                    .borrow()
                    .as_ref()
                    .is_some_and(|part| said.contains(part.as_str()))
                {
                    return Err(AppError::new("messenger unavailable"));
                }
                let hook = fx.messenger_hook.borrow().clone();
                if let Some(hook) = hook {
                    hook();
                }
                fx.messages.borrow_mut().push((chat_id, said));
                Ok(())
            })
        });
        let seed = self.random.get();
        self.random.set(seed + 1);
        let state = Cell::new(seed);
        let env = [
            ("TZ".to_owned(), "UTC".to_owned()),
            ("HOME".to_owned(), self.dir.path()),
        ]
        .into_iter()
        .collect();
        CampaignManagerOptions {
            storage: self.storage(),
            planner,
            task_manager: self.tasks(),
            messenger,
            project_root: root.to_owned(),
            health: ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
            env,
            db: self.db.clone(),
            random: Rc::new(move || {
                crate::campaign::campaign_manager::tests_manager::mulberry32(&state)
            }),
            implementation_revive_delay_ms: None,
            vision_provider: None,
            verify_compile: None,
            receipts_expected: None,
            build_player: None,
            run_playmode_suite: None,
            delivery_resume_delay_ms: None,
            run_player: None,
            device_installer: None,
            attach: None,
            independent_reviewer: None,
            max_requirement_rows: None,
            max_milestone_attempts: None,
            max_draft_attempts: None,
            approval_timeout_ms: None,
            retry_adoption_grace_ms: None,
            completed_settle_delay_ms: None,
            milestone_time_box_ms: None,
            project_lock_timeout_ms: None,
            style_analysis: None,
            acceptance_author: None,
            run_acceptance_suite: None,
            scope_gate_mode: None,
        }
    }

    /// The options with the fixture's compiler, suite, builder and player, and its timings.
    pub(super) fn gated_options(&self, planner: Rc<Planner>) -> CampaignManagerOptions {
        let mut options = self.timed_options(planner);
        options.run_playmode_suite = Some(self.suite_runner());
        options.verify_compile = Some(self.compiler());
        options.build_player = Some(self.builder());
        options.run_player = Some(self.player());
        options
    }

    /// The bare options with `retryAdoptionGraceMs: 10, completedSettleDelayMs: 0` and the
    /// hour's time box.
    pub(super) fn timed_options(&self, planner: Rc<Planner>) -> CampaignManagerOptions {
        let mut options = self.options(planner);
        options.retry_adoption_grace_ms = Some(10.0);
        options.completed_settle_delay_ms = Some(0.0);
        options.milestone_time_box_ms = Some(HOUR);
        options
    }

    pub(super) fn build(&self, options: CampaignManagerOptions) -> Rc<CampaignManager> {
        let manager = CampaignManager::new(options);
        self.live.borrow_mut().push(manager.clone());
        manager
    }

    /// `manager = new CampaignManager(options); manager.attachEvents()`.
    pub(super) fn start(&self, options: CampaignManagerOptions) -> Rc<CampaignManager> {
        let manager = self.build(options);
        manager.attach_events();
        self.set_manager(manager.clone());
        manager
    }

    // ---- the fakes the manager is given --------------------------------------------------

    pub(super) fn suite_runner(&self) -> RunPlaymodeSuite {
        let fx = self.rc();
        Rc::new(move |root, run_id| {
            let fx = fx.clone();
            Box::pin(async move {
                let record = fx.run_record_on_settle.borrow().clone();
                if let Some(record) = record {
                    write_suite_record(&root, &record, Some(&run_id));
                }
                Ok(None)
            })
        })
    }

    pub(super) fn compiler(&self) -> VerifyCompile {
        let fx = self.rc();
        Rc::new(move |_, _| {
            let fx = fx.clone();
            Box::pin(async move { Ok(fx.compile_verdict.borrow().clone()) })
        })
    }

    pub(super) fn builder(&self) -> BuildPlayer {
        let fx = self.rc();
        Rc::new(move |_, target, _| {
            let fx = fx.clone();
            Box::pin(async move {
                fx.build_targets_asked.borrow_mut().push(target);
                Ok(fx.build_verdict.borrow().clone())
            })
        })
    }

    pub(super) fn player(&self) -> RunPlayer {
        let fx = self.rc();
        Rc::new(move |root, artifact, _, _| {
            let fx = fx.clone();
            Box::pin(async move {
                fx.player_runs.borrow_mut().push(text(&artifact));
                let verdict = fx.player_verdict_on_run.borrow().clone();
                if let Some((ok, extra)) = verdict {
                    write_player_verdict(&root, ok, &extra);
                }
                let after = fx.after_player_run.borrow().clone();
                if let Some(after) = after {
                    after();
                }
                Ok::<_, PlayerFailure>(None)
            })
        })
    }

    // ---- what a sprint leaves behind -----------------------------------------------------

    fn on_task_completed(&self) {
        let verdict = self.playthrough_path();
        if exists(&verdict) {
            set_mtime(&verdict, now());
        }
        let record = self.run_record_on_settle.borrow().clone();
        if let Some(record) = record {
            write_suite_record(&self.root, &record, None);
        }
    }

    pub(super) fn playthrough_path(&self) -> String {
        self.path(&["Recordings", "playthrough", "playthrough-verdict.json"])
    }

    /// `writePlaythroughVerdict`.
    pub(super) fn write_playthrough_verdict(&self, ok: bool, extra: &[(&str, Value)]) -> String {
        mkdirs(&self.path(&["Recordings", "playthrough"]));
        let record = format!(
            r#"{{"scene":"Entry","session":1,"autoStarted":false,"actions":12,"outcome":"{}","reachedOutcome":{ok}}}"#,
            if ok { "Won" } else { "None" }
        );
        let path = self.playthrough_path();
        let extra: Vec<(String, Value)> = extra
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect();
        write(&path, &verdict_body(ok, &record, None, &extra));
        path
    }

    /// `frames` of the running game that a proof sprint captured.
    pub(super) fn write_frame(&self) {
        mkdirs(&self.path(&["Recordings", "playthrough"]));
        let mut bytes = vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
        bytes.extend(std::iter::repeat_n(7_u8, 4096));
        std::fs::write(
            self.path(&["Recordings", "playthrough", "frame_00099.png"]),
            bytes,
        )
        .unwrap();
    }

    // ---- driving a campaign --------------------------------------------------------------

    pub(super) fn get(&self, id: &str) -> StoredCampaign {
        self.storage().get(id).unwrap().unwrap()
    }

    pub(super) fn save(&self, campaign: &StoredCampaign) {
        self.storage().save(campaign).unwrap();
    }

    pub(super) fn state(&self, id: &str) -> CampaignState {
        self.get(id).state
    }

    /// The milestone's task id, at `at`.
    pub(super) fn task_of(&self, id: &str, at: usize) -> Option<String> {
        self.get(id).milestones[at].evidence.task_id.clone()
    }

    pub(super) fn messages_text(&self, join_with: &str) -> String {
        let messages = self.messages.borrow();
        let all: Vec<&str> = messages.iter().map(|(_, t)| t.as_str()).collect();
        all.join(join_with)
    }

    pub(super) fn last_message(&self) -> String {
        self.messages.borrow().last().unwrap().1.clone()
    }

    pub(super) fn submitted(&self) -> usize {
        self.tasks().submitted_len()
    }

    /// `manager.startFromGdd(ctx, gdd, path)`: the campaign's id.
    pub(super) fn start_gdd(&self, gdd: &str, path: Option<&str>) -> String {
        self.start_gdd_in("cli-local", gdd, path)
            .with(|c| c.id.clone())
    }

    pub(super) fn start_gdd_in(&self, chat: &str, gdd: &str, path: Option<&str>) -> CampaignCell {
        self.manager()
            .start_from_gdd(&ctx(chat), &js(gdd), path)
            .unwrap()
    }

    /// `settleMilestone(result, explicitTaskId)`.
    pub(super) fn settle(&self, result: &str) {
        let id = format!("task_{}", self.submitted());
        self.settle_task(result, &id);
    }

    pub(super) fn settle_task(&self, result: &str, task_id: &str) {
        self.tasks().set_verification(
            task_id,
            "All 42 tests passed (unfiltered — the whole PlayMode suite)",
            true,
        );
        self.tasks().emit("task:completed", task_id, result);
    }

    pub(super) fn fail(&self, task_id: &str, reason: &str) {
        self.tasks().emit("task:failed", task_id, reason);
    }

    pub(super) async fn wait_submitted(&self, n: usize) {
        wait_for(&format!("{n} tasks submitted"), || self.submitted() >= n).await;
        assert_eq!(self.submitted(), n);
    }

    /// Start on the fixture's design and walk to the final sprint.
    pub(super) async fn to_final(&self, gdd: &str) -> String {
        let id = self.start_gdd(gdd, Some("docs/Game_GDD.md"));
        self.wait_submitted(1).await;
        self.settle("sprint A done");
        self.wait_submitted(2).await;
        self.settle("sprint B done");
        self.wait_submitted(3).await;
        id
    }

    /// Until a new task is submitted or the campaign leaves `executing`.
    pub(super) async fn wait_moved(&self, id: &str, before: usize) {
        wait_for("a new task, or the campaign left executing", || {
            self.submitted() > before || self.state(id) != CampaignState::Executing
        })
        .await;
    }

    /// Settle the newest task with `result` until the campaign stops executing.
    pub(super) async fn drive(&self, id: &str, result: &str, rounds: usize) {
        for _ in 0..rounds {
            if self.state(id) != CampaignState::Executing {
                break;
            }
            let before = self.submitted();
            self.settle(result);
            self.wait_moved(id, before).await;
        }
    }

    pub(super) async fn wait_state(&self, id: &str, state: CampaignState) {
        wait_for(&format!("state {state:?}"), || self.state(id) == state).await;
    }
}

/// The record a settling sprint leaves: `measuredAt` now unless it says `null`.
fn write_suite_record(root: &str, record: &str, run_id: Option<&str>) {
    mkdirs(&join(&[root, "Recordings", "tests"]));
    let mut merged = Object::new();
    merged.insert("measuredAt", Value::from(iso(now())));
    if let Value::Object(given) = &parse(record) {
        for (key, value) in given.iter() {
            merged.insert(key.to_string_lossy().as_str(), value.clone());
        }
    }
    if let Some(run_id) = run_id {
        merged.insert("runId", Value::from(run_id));
    }
    let stampless = matches!(merged.get("measuredAt"), Some(Value::Null));
    let mut out = Object::new();
    for (key, value) in merged.iter() {
        if !(stampless && key.to_string_lossy() == "measuredAt") {
            out.insert(key.to_string_lossy().as_str(), value.clone());
        }
    }
    let body = sb_js::json::stringify(&Value::Object(out)).unwrap();
    write(
        &join(&[root, "Recordings", "tests", "playmode-last.json"]),
        &body,
    );
}

fn verdict_body(ok: bool, record: &str, perf: Option<&str>, extra: &[(String, Value)]) -> String {
    let reasons = if ok {
        ""
    } else {
        r#""session 1 never ended after 60 actions (phases seen: Playing)""#
    };
    let perf = perf.map_or_else(String::new, |p| format!(r#""perf":{p},"#));
    let base = format!(
        r#"{{"ok":{ok},"reasons":[{reasons}],"record":{record},"frames":{{"count":5,"flat":0,"maxMotionShare":0.3}},{perf}"measuredAt":"{}"}}"#,
        iso(now())
    );
    let parsed = parse(&base);
    let Value::Object(body) = &parsed else {
        unreachable!("a verdict is an object");
    };
    let mut body = body.clone();
    for (key, value) in extra {
        body.insert(key.as_str(), value.clone());
    }
    sb_js::json::stringify(&Value::Object(body)).unwrap()
}

/// `writePlayerVerdict(ok, extra, root)`.
pub(super) fn write_player_verdict(root: &str, ok: bool, extra: &[(String, Value)]) {
    mkdirs(&join(&[root, "Recordings", "player-playthrough"]));
    let record = format!(
        r#"{{"medium":"player","scene":"Entry","session":1,"autoStarted":false,"actions":12,"outcome":"{}","reachedOutcome":{ok}}}"#,
        if ok { "Won" } else { "None" }
    );
    let perf = r#"{"medium":"player","bootSeconds":1.1,"playSeconds":10,"playFrames":600,"avgFps":60,"worstFrameMs":40}"#;
    write(
        &join(&[
            root,
            "Recordings",
            "player-playthrough",
            "playthrough-verdict.json",
        ]),
        &verdict_body(ok, &record, Some(perf), extra),
    );
}

/// `extra` given as the text of a JSON object.
pub(super) fn extra(json: &str) -> Vec<(String, Value)> {
    let parsed = parse(json);
    let Value::Object(object) = &parsed else {
        unreachable!("extra is an object");
    };
    object
        .iter()
        .map(|(k, v)| (k.to_string_lossy(), v.clone()))
        .collect()
}

// ---- rows the cases write themselves -----------------------------------------------------

/// A campaign literal of a case: `executing`, on the fixture's project, stamped now.
pub(super) fn campaign(id: &str, chat: &str, root: &str) -> Campaign {
    Campaign {
        id: id.to_owned(),
        chat_id: chat.to_owned(),
        channel_type: "cli".into(),
        user_id: "u".into(),
        conversation_id: None,
        project_root: root.to_owned(),
        state: CampaignState::Executing,
        idea_text: None,
        started_from: None,
        gdd_path: None,
        gdd_to_confirm: None,
        plan_coverage: None,
        gdd_text: None,
        gdd_sha256: None,
        gdd_revision: None,
        draft_task_id: None,
        draft_attempts: 0.0,
        draft_deferred_since: None,
        milestones: Vec::new(),
        current_milestone: 0.0,
        created_at: now(),
        updated_at: now(),
        last_error: None,
        auto_revive_at: None,
        stop_requested_at: None,
        stop_generation: None,
        requirements: None,
        requirements_unreadable: None,
        check_faults: None,
        scope_gate_since: None,
        delivery: DeliveryState::default(),
    }
}

pub(super) fn cell(campaign: Campaign) -> CampaignCell {
    CampaignCell::new(campaign.into())
}

pub(super) fn milestone(
    id: &str,
    title: &str,
    prompt: &str,
    status: MilestoneStatus,
    attempts: f64,
) -> CampaignMilestone {
    CampaignMilestone {
        spec: MilestoneSpec {
            id: id.to_owned(),
            title: js(title),
            prompt: js(prompt),
            ..MilestoneSpec::default()
        },
        status,
        evidence: AttemptEvidence::default(),
        budgets: GateBudgets {
            attempts,
            ..GateBudgets::default()
        },
    }
}

/// A message sharing one document.
pub(super) fn share(name: &str, supplied: &str) -> IncomingMessage {
    IncomingMessage {
        channel_type: ChannelType::Cli,
        chat_id: "cli-local".into(),
        conversation_id: None,
        monitor_scope: None,
        user_id: "u1".into(),
        text: JsString::new(),
        attachments: Some(vec![Attachment {
            r#type: AttachmentType::Document,
            name: name.to_owned(),
            url: None,
            data: Some(supplied.as_bytes().to_vec()),
            mime_type: None,
            size: None,
        }]),
        reply_to: None,
        reply_token: None,
        timestamp: now(),
    }
}
