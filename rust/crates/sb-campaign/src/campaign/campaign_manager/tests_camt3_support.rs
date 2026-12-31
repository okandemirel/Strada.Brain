//! The world of `campaign-manager.test.ts` (lines 1-251 and its `beforeEach`): the fake task
//! manager, the fake planner and the collaborators the tests hand the manager, which is the
//! whole manager with no part stood in for. Times are real ones, as the original's are.

#![allow(clippy::unwrap_used, clippy::type_complexity, dead_code)]

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use sb_acceptance::campaign::campaign_storage::{
    CampaignStorage, CampaignStorageOptions, StoredCampaign,
};
use sb_acceptance::campaign::types::{MilestoneLadder, MilestonePlan, PlannedLadder};
use sb_config::config::scope_gate_mode::ScopeGateMode;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::channels::channel_messages_interface::{
    Attachment, ChannelType, IncomingMessage,
};
use sb_contracts::tasks::test_verdict::TaskTestVerdict;
use sb_contracts::tasks::types::{Task, TaskCancelReason, TaskStatus};
use sb_js::JsString;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_replay::TempDir;
use sb_sqlite::Db;
use sb_tasks::tasks::task_manager::SubmitOptions;

use super::commands::CampaignContext;
use super::manager::{
    CampaignManager, CampaignManagerOptions, PlayerFailure, RunAnswer, VisionProvider,
};
use super::planning::CampaignPlanning;
use super::scope_service::CompileVerdict;
use super::tasks::{CampaignTasks, SettleListener};
use super::{CampaignCell, CampaignMessenger};
use crate::Error;
use crate::campaign::campaign_planner::{
    CoverageGaps, CoverageIdentityOptions, CoverageMilestone, CoverageResolutionOptions,
};

pub(super) use sb_acceptance::campaign::types::PlayerBuildEvidence;

// ---------------------------------------------------------------- files

pub(super) fn now_ms() -> f64 {
    sb_rt::date_now()
}

pub(super) fn iso_now() -> String {
    sb_js::date::to_iso_string(now_ms()).unwrap()
}

pub(super) fn write(path: impl AsRef<Path>, body: impl AsRef<[u8]>) {
    let path = path.as_ref();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

/// `utimesSync(path, at, at)`.
pub(super) fn set_mtime(path: impl AsRef<Path>, at_ms: f64) {
    let at = SystemTime::UNIX_EPOCH + Duration::from_millis(at_ms as u64);
    let file = std::fs::File::options()
        .write(true)
        .open(path.as_ref())
        .unwrap();
    file.set_times(std::fs::FileTimes::new().set_accessed(at).set_modified(at))
        .unwrap();
}

/// A JSON value from JSON text (the tests' object literals).
pub(super) fn json(text: &str) -> sb_js::json::Value {
    sb_js::json::parse_js(&text.into()).unwrap()
}

/// `{ ...base, ...over }` written as JSON; both are object texts.
pub(super) fn spread(base: &str, over: &str) -> String {
    let mut out = json(base).as_object().cloned().expect("an object");
    let over = json(over);
    if let Some(over) = over.as_object() {
        for (k, v) in over.iter() {
            out.insert(k.to_string_lossy(), v.clone());
        }
    }
    sb_js::json::stringify(&sb_js::json::Value::Object(out)).unwrap()
}

/// The verdict file of a play-through: `dir_name` is `playthrough` or `player-playthrough`.
fn verdict_body(ok: bool, extra: &str, record: &str, perf: Option<&str>) -> String {
    let reasons = if ok {
        "[]".to_owned()
    } else {
        r#"["session 1 never ended after 60 actions (phases seen: Playing)"]"#.to_owned()
    };
    let perf = perf.map(|p| format!(r#""perf":{p},"#)).unwrap_or_default();
    let base = format!(
        r#"{{"ok":{ok},"reasons":{reasons},"record":{record},"frames":{{"count":5,"flat":0,"maxMotionShare":0.3}},{perf}"measuredAt":"{}"}}"#,
        iso_now()
    );
    spread(&base, extra)
}

/// `writePlaythroughVerdict(ok, extra)`; `extra` is an object's JSON text. Returns the path.
pub(super) fn write_playthrough_verdict(root: &str, ok: bool, extra: &str) -> String {
    let path = format!("{root}/Recordings/playthrough/playthrough-verdict.json");
    let outcome = if ok { "Won" } else { "None" };
    let record = format!(
        r#"{{"scene":"Entry","session":1,"autoStarted":false,"actions":12,"outcome":"{outcome}","reachedOutcome":{ok}}}"#
    );
    write(&path, verdict_body(ok, extra, &record, None));
    path
}

/// `writePlayerVerdict(ok, extra, root)`.
pub(super) fn write_player_verdict(root: &str, ok: bool, extra: &str) {
    let path = format!("{root}/Recordings/player-playthrough/playthrough-verdict.json");
    let outcome = if ok { "Won" } else { "None" };
    let record = format!(
        r#"{{"medium":"player","scene":"Entry","session":1,"autoStarted":false,"actions":12,"outcome":"{outcome}","reachedOutcome":{ok}}}"#
    );
    let perf = r#"{"medium":"player","bootSeconds":1.1,"playSeconds":10,"playFrames":600,"avgFps":60,"worstFrameMs":40}"#;
    write(&path, verdict_body(ok, extra, &record, Some(perf)));
}

/// The NUnit record: `record` is an object's JSON text; `measuredAt` is added unless it names
/// one, and `"measuredAt":null` leaves none.
pub(super) fn write_run_record(root: &str, record: &str, run_id: Option<&str>) {
    let body = spread(&format!(r#"{{"measuredAt":"{}"}}"#, iso_now()), record);
    let mut o = json(&body).as_object().cloned().expect("an object");
    if matches!(o.get("measuredAt"), Some(sb_js::json::Value::Null)) {
        o.remove("measuredAt");
    }
    if let Some(run_id) = run_id {
        o.insert("runId", sb_js::json::Value::from(run_id));
    }
    let body = sb_js::json::stringify(&sb_js::json::Value::Object(o)).unwrap();
    write(format!("{root}/Recordings/tests/playmode-last.json"), body);
}

pub(super) const GREEN_RECORD: &str =
    r#"{"total":42,"passed":42,"failed":0,"skipped":0,"unfiltered":true}"#;

// ---------------------------------------------------------------- fake task manager

/// What the harness's `onTaskCompleted` does, and the record a settling sprint leaves.
#[derive(Default)]
pub(super) struct Settling {
    /// `runRecordOnSettle`: an object's JSON text; `None` = the sprint ran no suite.
    pub(super) run_record: RefCell<Option<String>>,
    pub(super) project_root: RefCell<String>,
    /// `onTaskCompleted = undefined`.
    pub(super) off: Cell<bool>,
}

impl Settling {
    fn on_task_completed(&self) {
        if self.off.get() {
            return;
        }
        let root = self.project_root.borrow().clone();
        let verdict = format!("{root}/Recordings/playthrough/playthrough-verdict.json");
        if Path::new(&verdict).exists() {
            set_mtime(&verdict, now_ms());
        }
        if let Some(record) = self.run_record.borrow().as_deref() {
            write_run_record(&root, record, None);
        }
    }
}

struct Listening {
    id: u64,
    event: &'static str,
    listener: Rc<SettleListener>,
}

/// A `Map`: a key set again keeps its place.
type Ordered<V> = RefCell<Vec<(String, V)>>;

fn set<V>(map: &Ordered<V>, key: &str, value: V) {
    let mut map = map.borrow_mut();
    match map.iter_mut().find(|(k, _)| k == key) {
        Some(entry) => entry.1 = value,
        None => map.push((key.to_owned(), value)),
    }
}

fn get<V: Clone>(map: &Ordered<V>, key: &str) -> Option<V> {
    map.borrow()
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
}

#[derive(Clone, Debug)]
pub(super) struct Submitted {
    pub(super) chat_id: String,
    pub(super) prompt: String,
}

#[derive(Default)]
pub(super) struct FakeTasks {
    pub(super) submitted: RefCell<Vec<Submitted>>,
    pub(super) resumed: RefCell<Vec<String>>,
    counter: Cell<usize>,
    statuses: Ordered<TaskStatus>,
    parents: Ordered<String>,
    results: Ordered<JsString>,
    prompts: Ordered<JsString>,
    created_ats: Ordered<f64>,
    updated_ats: Ordered<f64>,
    verifications: Ordered<TaskTestVerdict>,
    pub(super) cancelled: RefCell<Vec<String>>,
    cancel_reasons: Ordered<Option<TaskCancelReason>>,
    pub(super) progress_blocks: Ordered<JsString>,
    listeners: RefCell<Vec<Listening>>,
    next_listener: Cell<u64>,
    pub(super) settling: Rc<Settling>,
}

fn blank_task(id: &str, status: TaskStatus) -> Task {
    Task {
        id: id.to_owned(),
        chat_id: String::new(),
        channel_type: String::new(),
        conversation_id: None,
        monitor_scope: None,
        user_id: None,
        goal_root_id: None,
        agent_id: None,
        campaign_id: None,
        title: JsString::new(),
        status,
        prompt: JsString::new(),
        result: None,
        verification: None,
        error: None,
        progress: Vec::new(),
        created_at: 0.0,
        updated_at: 0.0,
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

/// `{ testsGreen, detail, unfiltered }`.
pub(super) fn verdict(
    tests_green: Option<bool>,
    detail: &str,
    unfiltered: Option<bool>,
) -> TaskTestVerdict {
    TaskTestVerdict {
        tests_green,
        detail: detail.into(),
        unfiltered,
        ..TaskTestVerdict::default()
    }
}

impl FakeTasks {
    fn next_id(&self) -> String {
        self.counter.set(self.counter.get() + 1);
        format!("task_{}", self.counter.get())
    }

    /// `submit(chatId, channel, prompt, { parentId })`, as a test calls it too.
    pub(super) fn submit_task(
        &self,
        chat_id: &str,
        prompt: &JsString,
        parent_id: Option<&str>,
    ) -> Task {
        let id = self.next_id();
        self.submitted.borrow_mut().push(Submitted {
            chat_id: chat_id.to_owned(),
            prompt: prompt.to_string_lossy(),
        });
        set(&self.prompts, &id, prompt.clone());
        set(&self.statuses, &id, TaskStatus::Executing);
        set(&self.created_ats, &id, now_ms());
        if let Some(parent) = parent_id.filter(|p| !p.is_empty()) {
            set(&self.parents, &id, parent.to_owned());
        }
        let mut task = blank_task(&id, TaskStatus::Executing);
        task.chat_id = chat_id.to_owned();
        task
    }

    /// The number of submits so far.
    pub(super) fn count(&self) -> usize {
        self.submitted.borrow().len()
    }

    /// `tasks.submitted[i].prompt`.
    pub(super) fn prompt(&self, i: usize) -> String {
        self.submitted.borrow()[i].prompt.clone()
    }

    pub(super) fn set_created_at(&self, id: &str, at: f64) {
        set(&self.created_ats, id, at);
    }

    pub(super) fn set_updated_at(&self, id: &str, at: f64) {
        set(&self.updated_ats, id, at);
    }

    pub(super) fn set_verification(&self, id: &str, v: TaskTestVerdict) {
        set(&self.verifications, id, v);
    }

    pub(super) fn cancel_reason(&self, id: &str) -> Option<TaskCancelReason> {
        get(&self.cancel_reasons, id).flatten()
    }

    pub(super) fn set_cancel_reason(&self, id: &str, reason: Option<TaskCancelReason>) {
        set(&self.cancel_reasons, id, reason);
    }

    pub(super) fn status_of(&self, id: &str) -> Option<TaskStatus> {
        get(&self.statuses, id)
    }

    pub(super) fn mark_terminal(&self, id: &str, status: TaskStatus, result: Option<&str>) {
        set(&self.statuses, id, status);
        if let Some(result) = result {
            set(&self.results, id, result.into());
        }
    }

    pub(super) fn set_status(&self, id: &str, status: TaskStatus) {
        set(&self.statuses, id, status);
    }

    /// `addRetry(parentId, status)`.
    pub(super) fn add_retry(&self, parent_id: &str, status: TaskStatus) -> String {
        let id = self.next_id();
        set(&self.statuses, &id, status);
        set(&self.parents, &id, parent_id.to_owned());
        if let Some(inherited) = get(&self.prompts, parent_id).filter(|p| !p.is_empty()) {
            set(&self.prompts, &id, inherited);
        }
        id
    }

    /// `emit(event, taskId, payload)`.
    pub(super) fn emit(&self, event: &str, task_id: &str, payload: &str) {
        match event {
            "task:failed" => set(&self.statuses, task_id, TaskStatus::Failed),
            "task:blocked" => set(&self.statuses, task_id, TaskStatus::Blocked),
            "task:cancelled" => set(&self.statuses, task_id, TaskStatus::Cancelled),
            "task:completed" => {
                set(&self.statuses, task_id, TaskStatus::Completed);
                set(&self.results, task_id, payload.into());
                self.settling.on_task_completed();
            }
            _ => {}
        }
        let heard: Vec<Rc<SettleListener>> = self
            .listeners
            .borrow()
            .iter()
            .filter(|l| l.event == event)
            .map(|l| l.listener.clone())
            .collect();
        for listener in heard {
            listener(task_id, &payload.into()).unwrap();
        }
    }

    fn root_of(&self, task_id: &str) -> String {
        let mut current = task_id.to_owned();
        while let Some(parent) = get(&self.parents, &current) {
            current = parent;
        }
        current
    }

    fn in_lineage(&self, root_id: &str, task_id: &str) -> bool {
        let mut current = Some(task_id.to_owned());
        while let Some(id) = current.filter(|c| !c.is_empty()) {
            if id == root_id {
                return true;
            }
            current = get(&self.parents, &id);
        }
        false
    }

    fn status_row(&self, task_id: &str) -> Option<Task> {
        let status = get(&self.statuses, task_id)?;
        let mut task = blank_task(task_id, status);
        task.result = get(&self.results, task_id);
        task.created_at = get(&self.created_ats, task_id).unwrap_or_else(now_ms);
        task.updated_at = get(&self.updated_ats, task_id).unwrap_or_else(now_ms);
        task.verification = get(&self.verifications, task_id);
        task.parent_id = get(&self.parents, task_id);
        task.cancel_reason = self.cancel_reason(task_id);
        Some(task)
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
        Ok(self.submit_task(chat_id, prompt, options.parent_id.as_deref()))
    }

    fn get_status(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        Ok(self.status_row(task_id))
    }

    fn find_latest_lineage_task(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        let mut latest = task_id.to_owned();
        let parents = self.parents.borrow().clone();
        for (child, parent) in parents {
            if self.in_lineage(task_id, &parent) || parent == task_id {
                latest = child;
            }
        }
        Ok(self.status_row(&latest))
    }

    fn find_lineage_root_id(&self, task_id: &str) -> Result<Option<String>, AppError> {
        Ok(Some(self.root_of(task_id)))
    }

    fn is_in_lineage(&self, root_id: &str, task_id: &str) -> Result<bool, AppError> {
        Ok(self.in_lineage(root_id, task_id))
    }

    fn lineage_has_deliberate_stop(&self, task_id: &str) -> Result<bool, AppError> {
        let root = self.root_of(task_id);
        Ok(self.statuses.borrow().iter().any(|(id, status)| {
            *status == TaskStatus::Cancelled
                && self.cancel_reason(id) == Some(TaskCancelReason::User)
                && (*id == root || self.in_lineage(&root, id))
        }))
    }

    fn list_live_in_lineage(&self, task_id: &str) -> Result<Vec<Task>, AppError> {
        let root = self.root_of(task_id);
        Ok(self
            .statuses
            .borrow()
            .iter()
            .filter(|(id, status)| {
                !matches!(
                    status,
                    TaskStatus::Completed | TaskStatus::Cancelled | TaskStatus::Failed
                ) && (*id == root || self.in_lineage(&root, id))
            })
            .map(|(id, status)| blank_task(id, *status))
            .collect())
    }

    fn list_tasks(&self, chat_id: &str, limit: f64) -> Result<Vec<Task>, AppError> {
        let statuses = self.statuses.borrow();
        let from = statuses.len().saturating_sub(limit as usize);
        Ok(statuses[from..]
            .iter()
            .map(|(id, status)| {
                let mut task = blank_task(id, *status);
                task.chat_id = chat_id.to_owned();
                task.prompt = get(&self.prompts, id).unwrap_or_default();
                task
            })
            .collect())
    }

    fn cancel(&self, task_id: &str, reason: Option<TaskCancelReason>) -> Result<bool, AppError> {
        let current = get(&self.statuses, task_id);
        let terminal = matches!(
            current,
            Some(TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Cancelled)
        );
        if terminal {
            if current == Some(TaskStatus::Cancelled)
                && self.cancel_reason(task_id) == Some(TaskCancelReason::Superseded)
                && reason == Some(TaskCancelReason::User)
            {
                self.set_cancel_reason(task_id, reason);
                self.cancelled.borrow_mut().push(task_id.to_owned());
            }
            return Ok(false);
        }
        self.cancelled.borrow_mut().push(task_id.to_owned());
        self.set_cancel_reason(task_id, reason);
        set(&self.statuses, task_id, TaskStatus::Cancelled);
        Ok(true)
    }

    fn resume_task(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        self.resumed.borrow_mut().push(task_id.to_owned());
        let prompt = format!("resumed:{task_id}");
        Ok(Some(self.submit_task(
            "cli-local",
            &prompt.as_str().into(),
            None,
        )))
    }

    fn retry_task(&self, _task_id: &str) -> Result<Option<Task>, AppError> {
        Err(AppError::new(
            "this.taskManager.retryTask is not a function",
        ))
    }

    fn prior_progress_summary(&self, task_id: &str) -> Result<JsString, AppError> {
        Ok(get(&self.progress_blocks, task_id).unwrap_or_default())
    }

    fn on(&self, event: &'static str, listener: SettleListener) -> u64 {
        let id = self.next_listener.get() + 1;
        self.next_listener.set(id);
        self.listeners.borrow_mut().push(Listening {
            id,
            event,
            listener: Rc::new(listener),
        });
        id
    }

    fn off(&self, event: &'static str, id: u64) {
        self.listeners
            .borrow_mut()
            .retain(|l| !(l.id == id && l.event == event));
    }
}

// ---------------------------------------------------------------- fake planner

/// A ladder of `(title, prompt)`, as `planMilestones` answers it.
pub(super) fn ladder(milestones: &[(&str, &str)]) -> PlannedLadder {
    PlannedLadder {
        ladder: MilestoneLadder {
            milestones: milestones
                .iter()
                .map(|(title, prompt)| MilestonePlan {
                    title: (*title).into(),
                    prompt: (*prompt).into(),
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

/// `LADDER`.
pub(super) fn default_ladder() -> PlannedLadder {
    ladder(&[
        (
            "Sprint A — Foundations",
            "build the foundations, verify compile",
        ),
        ("Sprint B — Orchards", "build the orchards, PlayMode green"),
        (
            "Sprint C — Delivery",
            "integrate, full suite, DELIVERY REPORT",
        ),
    ])
}

type Planned = sb_contracts::LocalFuture<'static, Result<PlannedLadder, Error>>;
type Audited = sb_contracts::LocalFuture<'static, Result<Vec<String>, Error>>;
type Resolved = sb_contracts::LocalFuture<'static, Result<(Vec<String>, Vec<String>), Error>>;

/// `vi.fn().mockResolvedValue(value)`.
pub(super) fn ready<T: 'static>(value: T) -> sb_contracts::LocalFuture<'static, Result<T, Error>> {
    Box::pin(async move { Ok(value) })
}

/// The planner mock. A method a test's planner object does not have is `None` and fails as
/// calling `undefined` does; `complete` is never there.
pub(super) struct FakePlanner {
    pub(super) plan: RefCell<Rc<dyn Fn(&str) -> Planned>>,
    /// Each `planMilestones` call's GDD text.
    pub(super) plan_calls: RefCell<Vec<String>>,
    pub(super) audit: RefCell<Option<Rc<dyn Fn(&str, &[CoverageMilestone]) -> Audited>>>,
    pub(super) audit_calls: Cell<usize>,
    /// `(gdd, requirements)`.
    pub(super) resolve: RefCell<Option<Rc<dyn Fn(&str, &[String]) -> Resolved>>>,
    pub(super) resolve_calls: RefCell<Vec<Vec<String>>>,
}

impl FakePlanner {
    /// The `beforeEach` planner: LADDER, a clean audit, every requirement left open.
    pub(super) fn standard() -> Rc<Self> {
        let planner = Self::bare(default_ladder());
        planner.audits(&[]);
        *planner.resolve.borrow_mut() = Some(Rc::new(|_, reqs| ready((Vec::new(), reqs.to_vec()))));
        planner
    }

    /// `{ planMilestones }` only.
    pub(super) fn bare(planned: PlannedLadder) -> Rc<Self> {
        Rc::new(Self {
            plan: RefCell::new(Rc::new(move |_| ready(planned.clone()))),
            plan_calls: RefCell::default(),
            audit: RefCell::default(),
            audit_calls: Cell::new(0),
            resolve: RefCell::default(),
            resolve_calls: RefCell::default(),
        })
    }

    /// `{ planMilestones: LADDER, auditCoverage: gaps }`.
    pub(super) fn auditing(gaps: &[&str]) -> Rc<Self> {
        let planner = Self::bare(default_ladder());
        planner.audits(gaps);
        planner
    }

    pub(super) fn audits(&self, gaps: &[&str]) {
        let gaps: Vec<String> = gaps.iter().map(|g| (*g).to_owned()).collect();
        *self.audit.borrow_mut() = Some(Rc::new(move |_, _| ready(gaps.clone())));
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
        let gdd = gdd_text.to_string_lossy();
        self.plan_calls.borrow_mut().push(gdd.clone());
        let plan = self.plan.borrow().clone();
        plan(&gdd).await
    }

    fn has_complete(&self) -> bool {
        false
    }

    async fn complete(&self, _system: &str, _user: &JsString) -> Result<JsString, Error> {
        Err(Error::new("this.planner.complete is not a function"))
    }

    async fn resolve_coverage_gaps(
        &self,
        gdd_text: &JsString,
        requirements: &[JsString],
        _milestones: &[CoverageMilestone],
        _options: Option<&CoverageResolutionOptions>,
    ) -> Result<CoverageGaps, Error> {
        let reqs: Vec<String> = requirements.iter().map(JsString::to_string_lossy).collect();
        self.resolve_calls.borrow_mut().push(reqs.clone());
        let resolve = self.resolve.borrow().clone();
        let Some(resolve) = resolve else {
            return Err(Error::new(
                "this.planner.resolveCoverageGaps is not a function",
            ));
        };
        let (closed, open) = resolve(&gdd_text.to_string_lossy(), &reqs).await?;
        Ok(CoverageGaps {
            closed: closed.iter().map(|s| s.as_str().into()).collect(),
            open: open.iter().map(|s| s.as_str().into()).collect(),
            unasked: Default::default(),
        })
    }

    async fn audit_coverage(
        &self,
        gdd_text: &JsString,
        milestones: &[CoverageMilestone],
        _options: &CoverageIdentityOptions,
    ) -> Result<Vec<JsString>, Error> {
        self.audit_calls.set(self.audit_calls.get() + 1);
        let audit = self.audit.borrow().clone();
        let Some(audit) = audit else {
            return Err(Error::new("this.planner.auditCoverage is not a function"));
        };
        let gaps = audit(&gdd_text.to_string_lossy(), milestones).await?;
        Ok(gaps.iter().map(|s| s.as_str().into()).collect())
    }
}

// ---------------------------------------------------------------- collaborators

#[derive(Clone, Debug)]
pub(super) struct Told {
    pub(super) chat_id: String,
    pub(super) text: String,
}

#[derive(Clone, Debug)]
pub(super) struct Attached {
    pub(super) chat_id: String,
    pub(super) name: String,
    pub(super) url: Option<String>,
    pub(super) kind: String,
}

/// What the `let`s of the `describe` hold.
pub(super) struct Knobs {
    pub(super) messages: RefCell<Vec<Told>>,
    /// `messengerDownFor`: the send throws when this answers true.
    pub(super) messenger_down_for: RefCell<Option<Rc<dyn Fn(&str) -> bool>>>,
    pub(super) messenger_hook: RefCell<Option<Rc<dyn Fn()>>>,
    pub(super) compile_verdict: RefCell<CompileVerdict>,
    /// `visionChat`'s answer text; `None` = the empty answer.
    pub(super) vision_chat: RefCell<Option<Rc<dyn Fn() -> String>>>,
    pub(super) player_runs: RefCell<Vec<String>>,
    /// `playerVerdictOnRun`: `(ok, extra object text)`.
    pub(super) player_verdict_on_run: RefCell<Option<(bool, String)>>,
    pub(super) after_player_run: RefCell<Option<Rc<dyn Fn()>>>,
    pub(super) attached: RefCell<Vec<Attached>>,
    pub(super) build_targets_asked: RefCell<Vec<Option<String>>>,
    pub(super) build_verdict: RefCell<PlayerBuildEvidence>,
}

/// `{ ok, ran }` and what else a test adds.
pub(super) fn compile(ok: bool, ran: bool) -> CompileVerdict {
    CompileVerdict {
        ok,
        ran,
        receipt: None,
        errors: None,
        detail: None,
        refused: None,
    }
}

impl Default for Knobs {
    fn default() -> Self {
        Self {
            messages: RefCell::default(),
            messenger_down_for: RefCell::default(),
            messenger_hook: RefCell::default(),
            compile_verdict: RefCell::new(compile(true, true)),
            vision_chat: RefCell::default(),
            player_runs: RefCell::default(),
            player_verdict_on_run: RefCell::new(Some((true, "{}".to_owned()))),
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
        }
    }
}

struct Vision(Rc<Knobs>);

#[async_trait::async_trait(?Send)]
impl IAIProvider for Vision {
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
        let said = self.0.vision_chat.borrow().clone();
        Ok(ProviderResponse {
            text: said.map_or_else(JsString::new, |said| said().as_str().into()),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: None,
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

// ---------------------------------------------------------------- harness

pub(super) struct Harness {
    pub(super) dir: TempDir,
    pub(super) project_root: String,
    pub(super) db: Db,
    pub(super) knobs: Rc<Knobs>,
    pub(super) settling: Rc<Settling>,
    storage: RefCell<Rc<CampaignStorage>>,
    tasks: RefCell<Rc<FakeTasks>>,
    planner: RefCell<Rc<FakePlanner>>,
    manager: RefCell<Option<Rc<CampaignManager>>>,
    live: RefCell<Vec<Rc<CampaignManager>>>,
    pub(super) health: ProviderHealthRegistry,
}

pub(super) fn ctx() -> CampaignContext {
    CampaignContext {
        chat_id: "cli-local".to_owned(),
        channel_type: "cli".to_owned(),
        user_id: "u1".to_owned(),
        conversation_id: None,
    }
}

pub(super) fn message(chat_id: &str, user_id: &str, text: &str) -> IncomingMessage {
    IncomingMessage {
        channel_type: ChannelType::from("cli"),
        chat_id: chat_id.to_owned(),
        conversation_id: None,
        monitor_scope: None,
        user_id: user_id.to_owned(),
        text: text.into(),
        attachments: None,
        reply_to: None,
        reply_token: None,
        timestamp: now_ms(),
    }
}

fn open_storage(db: &Db, path: &str) -> Rc<CampaignStorage> {
    Rc::new(CampaignStorage::new(db.clone(), path, CampaignStorageOptions::default()).unwrap())
}

/// One `it`: the `beforeEach` world, the body, the `afterEach`.
pub(super) fn run_case<F: std::future::Future<Output = ()> + 'static>(
    body: impl FnOnce(Rc<Harness>) -> F + 'static,
) {
    let hooks = sb_rt::Hooks {
        rejection: Box::new(|_, _| {}),
        ..sb_rt::Hooks::default()
    };
    sb_rt::run_with(hooks, async move {
        let harness = Harness::new();
        body(harness.clone()).await;
        harness.tear_down().await;
    })
    .unwrap();
}

impl Harness {
    fn new() -> Rc<Self> {
        let dir = TempDir::new().unwrap();
        let project_root = format!("{}/project", dir.path());
        write(
            format!("{project_root}/docs/Game_GDD.md"),
            "# Test GDD\n\nUnlock table: ...",
        );
        write_playthrough_verdict(&project_root, true, "{}");
        let db = Db::spawn().unwrap();
        let storage = open_storage(&db, &format!("{}/campaigns.db", dir.path()));
        let settling = Rc::new(Settling::default());
        *settling.run_record.borrow_mut() = Some(GREEN_RECORD.to_owned());
        *settling.project_root.borrow_mut() = project_root.clone();
        let tasks = Rc::new(FakeTasks {
            settling: settling.clone(),
            ..FakeTasks::default()
        });
        let harness = Rc::new(Self {
            dir,
            project_root,
            db,
            knobs: Rc::default(),
            settling,
            storage: RefCell::new(storage),
            tasks: RefCell::new(tasks),
            planner: RefCell::new(FakePlanner::standard()),
            manager: RefCell::default(),
            live: RefCell::default(),
            health: ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
        });
        let h = harness.clone();
        harness.build(move |o| {
            h.with_suite(o);
            h.with_compile(o);
            h.with_builder(o);
            h.with_player(o);
            h.with_vision(o);
            h.with_attach(o);
            o.implementation_revive_delay_ms = Some(10.0);
        });
        harness.manager().attach_events();
        harness
    }

    async fn tear_down(&self) {
        let live = std::mem::take(&mut *self.live.borrow_mut());
        for manager in live {
            let _ = manager.dispose().unwrap().await;
        }
        let _ = self.storage().close();
    }

    pub(super) fn storage(&self) -> Rc<CampaignStorage> {
        self.storage.borrow().clone()
    }

    pub(super) fn tasks(&self) -> Rc<FakeTasks> {
        self.tasks.borrow().clone()
    }

    pub(super) fn planner(&self) -> Rc<FakePlanner> {
        self.planner.borrow().clone()
    }

    pub(super) fn manager(&self) -> Rc<CampaignManager> {
        self.manager.borrow().clone().unwrap()
    }

    /// `tasks = new FakeTaskManager(); storage.close(); storage = new CampaignStorage(name)`.
    pub(super) fn fresh(&self, db_name: &str) {
        *self.tasks.borrow_mut() = Rc::new(FakeTasks {
            settling: self.settling.clone(),
            ..FakeTasks::default()
        });
        self.reopen_storage(db_name);
    }

    pub(super) fn reopen_storage(&self, db_name: &str) {
        let _ = self.storage().close();
        let storage = open_storage(&self.db, &format!("{}/{db_name}", self.dir.path()));
        *self.storage.borrow_mut() = storage;
    }

    pub(super) fn set_planner(&self, planner: Rc<FakePlanner>) {
        *self.planner.borrow_mut() = planner;
    }

    /// `new CampaignManager({ storage, planner, taskManager, messenger, projectRoot,
    /// retryAdoptionGraceMs: 10, completedSettleDelayMs: 0, milestoneTimeBoxMs: 1h })`, and what
    /// `add` puts beside them. Becomes `manager`; events are not attached.
    pub(super) fn build(
        &self,
        add: impl FnOnce(&mut CampaignManagerOptions),
    ) -> Rc<CampaignManager> {
        let knobs = self.knobs.clone();
        let messenger: CampaignMessenger = Rc::new(move |chat_id, text| {
            let knobs = knobs.clone();
            Box::pin(async move {
                let text = text.to_string_lossy();
                let down = knobs.messenger_down_for.borrow().clone();
                if down.is_some_and(|down| down(&text)) {
                    return Err(AppError::new("messenger unavailable"));
                }
                let hook = knobs.messenger_hook.borrow().clone();
                if let Some(hook) = hook {
                    hook();
                }
                knobs.messages.borrow_mut().push(Told { chat_id, text });
                Ok(())
            })
        });
        let state = Cell::new(7 + self.live.borrow().len() as u32);
        let env = [
            ("TZ".to_owned(), "UTC".to_owned()),
            ("HOME".to_owned(), self.dir.path().to_string()),
        ]
        .into_iter()
        .collect();
        let mut options = CampaignManagerOptions {
            storage: self.storage(),
            planner: self.planner(),
            task_manager: self.tasks(),
            messenger,
            project_root: self.project_root.clone(),
            health: self.health.clone(),
            env,
            db: self.db.clone(),
            random: Rc::new(move || super::tests_manager::mulberry32(&state)),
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
            retry_adoption_grace_ms: Some(10.0),
            completed_settle_delay_ms: Some(0.0),
            milestone_time_box_ms: Some(60.0 * 60_000.0),
            project_lock_timeout_ms: None,
            style_analysis: None,
            acceptance_author: None,
            run_acceptance_suite: None,
            scope_gate_mode: None,
        };
        add(&mut options);
        let manager = CampaignManager::new(options);
        self.live.borrow_mut().push(manager.clone());
        *self.manager.borrow_mut() = Some(manager.clone());
        manager
    }

    /// `runPlaymodeSuite: suiteRunner`.
    pub(super) fn with_suite(&self, o: &mut CampaignManagerOptions) {
        let settling = self.settling.clone();
        o.run_playmode_suite = Some(Rc::new(move |root, run_id| {
            let settling = settling.clone();
            Box::pin(async move {
                if let Some(record) = settling.run_record.borrow().as_deref() {
                    write_run_record(&root, record, Some(&run_id));
                }
                Ok(None::<RunAnswer>)
            })
        }));
    }

    /// `verifyCompile: async () => compileVerdict`.
    pub(super) fn with_compile(&self, o: &mut CampaignManagerOptions) {
        let knobs = self.knobs.clone();
        o.verify_compile = Some(Rc::new(move |_, _| {
            let verdict = knobs.compile_verdict.borrow().clone();
            Box::pin(async move { Ok(verdict) })
        }));
    }

    /// `buildPlayer`: notes the target and answers `buildVerdict`.
    pub(super) fn with_builder(&self, o: &mut CampaignManagerOptions) {
        let knobs = self.knobs.clone();
        o.build_player = Some(Rc::new(move |_, target, _| {
            knobs.build_targets_asked.borrow_mut().push(target);
            let verdict = knobs.build_verdict.borrow().clone();
            Box::pin(async move { Ok(verdict) })
        }));
    }

    /// The fake `runPlayer`.
    pub(super) fn with_player(&self, o: &mut CampaignManagerOptions) {
        let knobs = self.knobs.clone();
        o.run_player = Some(Rc::new(move |root, artifact, _, _| {
            let knobs = knobs.clone();
            Box::pin(async move {
                knobs
                    .player_runs
                    .borrow_mut()
                    .push(artifact.to_string_lossy());
                let verdict = knobs.player_verdict_on_run.borrow().clone();
                if let Some((ok, extra)) = verdict {
                    write_player_verdict(&root, ok, &extra);
                }
                let after = knobs.after_player_run.borrow().clone();
                if let Some(after) = after {
                    after();
                }
                Ok::<_, PlayerFailure>(None)
            })
        }));
    }

    pub(super) fn with_vision(&self, o: &mut CampaignManagerOptions) {
        o.vision_provider = Some(VisionProvider {
            provider: Rc::new(Vision(self.knobs.clone())),
            name: "vision".to_owned(),
        });
    }

    pub(super) fn with_attach(&self, o: &mut CampaignManagerOptions) {
        let knobs = self.knobs.clone();
        o.attach = Some(Rc::new(move |chat_id, a: Attachment| {
            knobs.attached.borrow_mut().push(Attached {
                chat_id,
                name: a.name.clone(),
                url: a.url.clone(),
                kind: format!("{:?}", a.r#type).to_lowercase(),
            });
            Box::pin(async move { Ok(()) })
        }));
    }

    pub(super) fn stored(&self, id: &str) -> StoredCampaign {
        self.storage().get(id).unwrap().unwrap()
    }

    /// `storage.save`.
    pub(super) fn save(&self, campaign: &StoredCampaign) {
        self.storage().save(campaign).unwrap();
    }

    /// `manager.startFromGdd(ctx, text, "docs/Game_GDD.md")`.
    pub(super) fn start(&self, gdd: &str) -> CampaignCell {
        self.manager()
            .start_from_gdd(&ctx(), &gdd.into(), Some("docs/Game_GDD.md"))
            .unwrap()
    }

    pub(super) fn submitted(&self) -> usize {
        self.tasks().count()
    }

    /// `messages.some((m) => m.text.includes(part))`.
    pub(super) fn told(&self, part: &str) -> bool {
        self.knobs
            .messages
            .borrow()
            .iter()
            .any(|m| m.text.contains(part))
    }

    pub(super) fn texts(&self) -> Vec<String> {
        self.knobs
            .messages
            .borrow()
            .iter()
            .map(|m| m.text.clone())
            .collect()
    }

    pub(super) fn last_text(&self) -> String {
        self.texts().pop().unwrap_or_default()
    }

    /// `vi.waitFor`: polls every 50 ms until true, for 60 s.
    #[track_caller]
    pub(super) fn wait_for<'a>(
        &self,
        what: impl Fn() -> bool + 'a,
    ) -> impl std::future::Future<Output = ()> + 'a {
        let at = std::panic::Location::caller();
        async move {
            let until = std::time::Instant::now() + Duration::from_secs(60);
            while !what() {
                assert!(std::time::Instant::now() < until, "never reached: {at}");
                sleep(50.0).await;
            }
        }
    }

    /// `await waitFor(() => expect(tasks.submitted).toHaveLength(n))`.
    #[track_caller]
    pub(super) fn wait_submitted(&self, n: usize) -> impl std::future::Future<Output = ()> + '_ {
        self.wait_for(move || self.submitted() == n)
    }

    /// `settleMilestone(result, explicitTaskId?)`.
    pub(super) fn settle(&self, result: &str) {
        let id = format!("task_{}", self.submitted());
        self.settle_task(&id, result);
    }

    pub(super) fn settle_task(&self, task_id: &str, result: &str) {
        self.tasks().set_verification(
            task_id,
            verdict(
                Some(true),
                "All 42 tests passed (unfiltered — the whole PlayMode suite)",
                Some(true),
            ),
        );
        self.tasks().emit("task:completed", task_id, result);
    }

    /// `failUntilStopped(campaignId, reason)`.
    pub(super) async fn fail_until_stopped(&self, campaign_id: &str, reason: &str) {
        for _ in 0..12 {
            let current = self.stored(campaign_id);
            let c = &current.campaign;
            use sb_acceptance::campaign::model::CampaignState as S;
            if (c.state == S::Failed && c.auto_revive_at.unwrap_or(0.0) == 0.0)
                || c.state == S::Done
            {
                return;
            }
            let submitted = self.submitted();
            self.tasks()
                .emit("task:failed", &format!("task_{submitted}"), reason);
            self.wait_for(|| {
                let after = self.stored(campaign_id).campaign;
                let stopped =
                    after.state == S::Failed && after.auto_revive_at.unwrap_or(0.0) == 0.0;
                stopped || self.submitted() > submitted
            })
            .await;
        }
        panic!("campaign {campaign_id} never stopped after 12 failed rounds");
    }
}

/// `await new Promise((r) => setTimeout(r, ms))`.
pub(super) async fn sleep(ms: f64) {
    sb_rt::sleep(ms).await;
}

/// The repository root as a `PathBuf`, for a file under the project.
pub(super) fn under(root: &str, rel: &str) -> PathBuf {
    Path::new(root).join(rel)
}
