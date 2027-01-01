//! What a scenario hands in or changes: the options of a task, a worker envelope, a manager that
//! fails, the project's own history.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::AppError;
use sb_contracts::agents::multi::workspace_lease_manager::WorkspaceLease;
use sb_contracts::agents::providers::provider_core_interface::{MessageContent, UserContent};
use sb_contracts::agents::supervisor::supervisor_types::WorkerRunMode;
use sb_contracts::channels::channel_messages_interface::{Attachment, AttachmentType};
use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::tasks::orchestrator_contract::{
    IBackgroundExecutor, IOrchestrator, ProgressSink,
};
use sb_contracts::tasks::test_verdict::TaskTestVerdict;
use sb_contracts::tasks::types::{
    GoalContext, SupervisorMode, Task, TaskStatus, TaskWorkspacePolicy,
};
use sb_contracts::types::index::ImageSource;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_rt::AbortSignal;
use sb_tasks::tasks::background_executor::{
    BackgroundExecutor, ExecutorTasks, SupervisorAdmitter, WorkerRunParams, admission_hook,
};
use sb_tasks::tasks::task_manager::{SubmitOptions, TaskManager};

use super::fakes::Orchestrator;
use super::{git, goal_tree};
use crate::common::{arr, flag, opt, text};

fn said(value: &Value, key: &str) -> Option<String> {
    opt(value, key)
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

/// `userContent`: a text, or text and image blocks.
fn content(value: &Value) -> Option<UserContent> {
    let given = opt(value, "userContent")?;
    if let Some(line) = given.as_str() {
        return Some(UserContent::Text(line.clone()));
    }
    let blocks = given.as_array().unwrap_or_default().iter();
    Some(UserContent::Blocks(
        blocks
            .map(|b| match opt(b, "source") {
                Some(source) => MessageContent::Image {
                    source: ImageSource::Url {
                        url: text(source, "url").to_string(),
                    },
                },
                None => MessageContent::Text {
                    text: text(b, "text"),
                },
            })
            .collect(),
    ))
}

pub fn content_value(content: &UserContent) -> Value {
    match content {
        UserContent::Text(line) => line.clone().into(),
        UserContent::Blocks(blocks) => blocks
            .iter()
            .map(|b| match b {
                MessageContent::Text { text } => {
                    object(vec![("type", "text".into()), ("text", text.clone().into())])
                }
                MessageContent::Image {
                    source: ImageSource::Url { url },
                } => object(vec![
                    ("type", "image".into()),
                    (
                        "source",
                        object(vec![("type", "url".into()), ("url", url.as_str().into())]),
                    ),
                ]),
                _ => Value::Null,
            })
            .collect::<Vec<_>>()
            .into(),
    }
}

fn object(fields: Vec<(&str, Value)>) -> Value {
    Value::Object(fields.into_iter().collect::<Object>())
}

fn attachments(value: &Value) -> Option<Vec<Attachment>> {
    let given = opt(value, "attachments")?.as_array()?;
    Some(
        given
            .iter()
            .map(|a| Attachment {
                r#type: AttachmentType::parse(&text(a, "type").to_string()).unwrap(),
                name: text(a, "name").to_string(),
                url: said(a, "url"),
                data: said(a, "data").map(String::into_bytes),
                mime_type: said(a, "mimeType"),
                size: opt(a, "size").and_then(Value::as_number),
            })
            .collect(),
    )
}

/// The attachments with the length of their data in its place.
pub fn attachments_value(attachments: &[Attachment]) -> Value {
    let one = |a: &Attachment| {
        let mut out = Object::new();
        out.insert("type", a.r#type.as_str());
        out.insert("name", a.name.as_str());
        if let Some(url) = &a.url {
            out.insert("url", url.as_str());
        }
        if let Some(data) = &a.data {
            out.insert("data", data.len() as f64);
        }
        if let Some(mime) = &a.mime_type {
            out.insert("mimeType", mime.as_str());
        }
        if let Some(size) = a.size {
            out.insert("size", size);
        }
        Value::Object(out)
    };
    attachments.iter().map(one).collect::<Vec<_>>().into()
}

pub fn options(value: &Value, created: &[String], start: f64) -> SubmitOptions {
    let said = |key: &str| said(value, key);
    SubmitOptions {
        origin: said("origin").and_then(|v| TaskOrigin::parse(&v)),
        trigger_name: said("triggerName"),
        workspace_policy: said("workspacePolicy").and_then(|v| TaskWorkspacePolicy::parse(&v)),
        supervisor_mode: said("supervisorMode").and_then(|v| SupervisorMode::parse(&v)),
        goal_tree: opt(value, "goalTree").map(|t| goal_tree(t, start)),
        force_shared_planning: opt(value, "forceSharedPlanning").and_then(Value::as_bool),
        user_content: content(value),
        attachments: attachments(value),
        orchestrator: flag(value, "orchestrator")
            .then(|| Rc::new(Orchestrator { admitter: None }) as Rc<dyn IOrchestrator>),
        conversation_id: said("conversationId"),
        user_id: said("userId"),
        parent_id: opt(value, "parentId").map(|p| {
            p.as_str()
                .map(ToString::to_string)
                .unwrap_or_else(|| created[p.as_number().unwrap() as usize].clone())
        }),
        goal_root_id: said("goalRootId"),
        agent_id: said("agentId"),
        campaign_id: said("campaignId"),
    }
}

/// The parameters of a direct `runWorkerEnvelope` call.
pub fn envelope(
    op: &Value,
    signal: AbortSignal,
    on_progress: ProgressSink,
    lease: Option<Rc<dyn WorkspaceLease>>,
    dir: &str,
) -> WorkerRunParams {
    let none = Value::Null;
    let more = opt(op, "params").unwrap_or(&none);
    let said = |key: &str| said(more, key);
    WorkerRunParams {
        mode: opt(op, "mode")
            .and_then(Value::as_str)
            .and_then(|m| WorkerRunMode::parse(&m.to_string()))
            .unwrap_or(WorkerRunMode::Delegated),
        prompt: text(op, "prompt"),
        signal,
        on_progress,
        chat_id: "c1".to_owned(),
        task_run_id: text(op, "run").to_string(),
        channel_type: "web".to_owned(),
        conversation_id: said("conversationId"),
        user_id: said("userId"),
        assigned_provider: said("assignedProvider"),
        assigned_model: said("assignedModel"),
        attachments: attachments(more),
        user_content: content(more).map(Some),
        on_usage: None,
        workspace_lease: lease,
        workspace_source_root: flag(op, "sourceRoot").then(|| dir.to_owned()),
        workspace_policy: said("workspacePolicy").and_then(|v| TaskWorkspacePolicy::parse(&v)),
        supervisor_mode: said("supervisorMode").and_then(|v| SupervisorMode::parse(&v)),
        goal_context: opt(more, "goalContext").map(|g| GoalContext {
            root_id: text(g, "rootId").to_string(),
            node_id: text(g, "nodeId").to_string(),
        }),
        monitor_scope: said("monitorScope"),
        child_budget: None,
    }
}

/// The executor's host, which keeps what the executor wants to hear about every tool call.
pub struct Host {
    pub admitter: Option<Rc<dyn SupervisorAdmitter>>,
    pub tool_ran: RefCell<Option<Rc<dyn Fn()>>>,
}

impl IOrchestrator for Host {
    fn create_agent_core_port(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no port"))
    }
    fn get_agent_core_clock(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no clock"))
    }
    fn supervisor_admission(&self) -> Option<Rc<dyn std::any::Any>> {
        self.admitter.clone().map(admission_hook)
    }
    fn set_liveness_callback(&self, callback: Rc<dyn Fn()>) {
        *self.tool_ran.borrow_mut() = Some(callback);
    }
}

/// The executor as the task manager sees it, giving every task this parent episode.
pub struct Scoped {
    pub executor: BackgroundExecutor,
    pub monitor_scope: Option<String>,
    /// `estimatedCostUsd` by the start of the prompt.
    pub estimates: Vec<(String, f64)>,
}

impl IBackgroundExecutor for Scoped {
    fn enqueue(
        &self,
        mut task: Task,
        signal: AbortSignal,
        on_progress: ProgressSink,
    ) -> Result<(), AppError> {
        if self.monitor_scope.is_some() {
            task.monitor_scope = self.monitor_scope.clone();
        }
        let prompt = task.prompt.to_string_lossy();
        if let Some((_, own)) = self
            .estimates
            .iter()
            .find(|(tag, _)| prompt.starts_with(tag))
        {
            task.estimated_cost_usd = Some(*own);
        }
        self.executor.enqueue(task, signal, on_progress)
    }
    fn pause_conversation(&self, key: &str) -> Result<(), AppError> {
        IBackgroundExecutor::pause_conversation(&self.executor, key)
    }
    fn resume_conversation(&self, key: &str) -> Result<(), AppError> {
        IBackgroundExecutor::resume_conversation(&self.executor, key)
    }
    fn is_conversation_paused(&self, key: &str) -> Result<bool, AppError> {
        IBackgroundExecutor::is_conversation_paused(&self.executor, key)
    }
}

/// The task manager with the first calls of some methods throwing, as the script says.
pub struct Faulty {
    manager: Rc<TaskManager>,
    script: RefCell<LinkedHashMap<String, VecDeque<bool>>>,
}

impl Faulty {
    pub fn new(manager: Rc<TaskManager>, faults: &Value) -> Self {
        let mut script = LinkedHashMap::new();
        if let Value::Object(faults) = faults {
            for (name, calls) in faults.iter() {
                let calls = calls.as_array().unwrap_or_default().iter();
                let calls = calls.map(|c| c.as_number().is_some_and(|n| n != 0.0));
                script.insert(name.to_string(), calls.collect());
            }
        }
        Self {
            manager,
            script: RefCell::new(script),
        }
    }

    fn call<T>(
        &self,
        name: &str,
        call: impl FnOnce(&dyn ExecutorTasks) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let throws = self
            .script
            .borrow_mut()
            .get_mut(name)
            .and_then(VecDeque::pop_front);
        if throws == Some(true) {
            return Err(AppError::new(format!("{name} broke")));
        }
        call(&*self.manager)
    }
}

impl ExecutorTasks for Faulty {
    fn update_status(&self, id: &str, status: TaskStatus) -> Result<(), AppError> {
        self.call("updateStatus", |m| m.update_status(id, status))
    }
    fn complete(&self, id: &str, result: &JsString) -> Result<(), AppError> {
        self.call("complete", |m| m.complete(id, result))
    }
    fn fail(&self, id: &str, error: &JsString) -> Result<(), AppError> {
        self.call("fail", |m| m.fail(id, error))
    }
    fn block(&self, id: &str, reason: &JsString) -> Result<(), AppError> {
        self.call("block", |m| m.block(id, reason))
    }
    fn append_task_notice(&self, id: &str, notice: &JsString) -> Result<(), AppError> {
        self.call("appendTaskNotice", |m| m.append_task_notice(id, notice))
    }
    fn announce_blocked_once(
        &self,
        id: &str,
        f: &mut dyn FnMut() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        self.call("announceBlockedOnce", |m| m.announce_blocked_once(id, f))
    }
    fn attach_goal_root(&self, task_id: &str, root: &str) -> Result<(), AppError> {
        self.call("attachGoalRoot", |m| m.attach_goal_root(task_id, root))
    }
    fn retry_goal_root(&self, root: &str) -> Result<Option<Task>, AppError> {
        self.call("retryGoalRoot", |m| m.retry_goal_root(root))
    }
    fn replan_goal_root(&self, root: &str, reasons: &[JsString]) -> Result<Option<Task>, AppError> {
        self.call("replanGoalRoot", |m| m.replan_goal_root(root, reasons))
    }
    fn retry_task(&self, id: &str) -> Result<Option<Task>, AppError> {
        self.call("retryTask", |m| m.retry_task(id))
    }
    fn resume_task(&self, id: &str) -> Result<Option<Task>, AppError> {
        self.call("resumeTask", |m| m.resume_task(id))
    }
    fn list_stuck_executing(&self, older: f64) -> Result<Vec<Task>, AppError> {
        self.call("listStuckExecuting", |m| m.list_stuck_executing(older))
    }
    fn list_recoverable_tasks(&self, limit: f64) -> Result<Vec<Task>, AppError> {
        self.call("listRecoverableTasks", |m| m.list_recoverable_tasks(limit))
    }
    fn list_paused_by_restart(&self, limit: f64) -> Result<Vec<Task>, AppError> {
        self.call("listPausedByRestart", |m| m.list_paused_by_restart(limit))
    }
    fn list_tasks(&self, chat: &str, limit: f64) -> Result<Vec<Task>, AppError> {
        self.call("listTasks", |m| m.list_tasks(chat, limit))
    }
    fn get_status(&self, id: &str) -> Result<Option<Task>, AppError> {
        self.call("getStatus", |m| m.get_status(id))
    }
    fn has_active_foreground_tasks(&self) -> Result<bool, AppError> {
        self.call("hasActiveForegroundTasks", |m| {
            m.has_active_foreground_tasks()
        })
    }
    fn touch(&self, id: &str) -> Result<(), AppError> {
        self.call("touch", |m| m.touch(id))
    }
    fn set_verification(&self, id: &str, verdict: &TaskTestVerdict) {
        ExecutorTasks::set_verification(&*self.manager, id, verdict);
    }
    fn find_lineage_root_id(&self, id: &str) -> Option<Result<Option<String>, AppError>> {
        Some(self.call("findLineageRootId", |m| {
            m.find_lineage_root_id(id).unwrap_or(Ok(None))
        }))
    }
    fn find_latest_lineage_task(&self, root: &str) -> Result<Option<Task>, AppError> {
        self.call("findLatestLineageTask", |m| {
            m.find_latest_lineage_task(root)
        })
    }
    fn replay_in_flight(&self, id: &str) -> bool {
        ExecutorTasks::replay_in_flight(&*self.manager, id)
    }
}

fn write_files(root: &str, files: Option<&Value>) -> Vec<String> {
    let Some(Value::Object(files)) = files else {
        return Vec::new();
    };
    let write = |(name, text): (&JsString, &Value)| {
        let text = text.as_str().unwrap().to_string();
        std::fs::write(format!("{root}/{name}"), text).unwrap();
        name.to_string()
    };
    files.iter().map(write).collect()
}

/// Writes the files and commits them, or an empty commit, under this message.
fn commit_files(root: &str, files: Option<&Value>, message: &str) {
    for name in write_files(root, files) {
        git(root, &["add", "--", &name]);
    }
    git(root, &["commit", "-q", "--allow-empty", "-m", message]);
}

pub fn branch_off(root: &str, name: &str, files: Option<&Value>, from: &str) {
    git(root, &["checkout", "-q", "-b", name, from]);
    commit_files(root, files, name);
    git(root, &["checkout", "-q", "main"]);
}

/// The steps of a `repo` operation.
pub fn change_repo(root: &str, op: &Value) {
    for step in arr(op, "steps") {
        if let Some(message) = said(step, "commit") {
            commit_files(root, opt(step, "files"), &message);
        } else if let Some(name) = said(step, "branch") {
            branch_off(root, &name, opt(step, "files"), "main");
        } else if opt(step, "git").is_some() {
            let args = super::strings_of(step, "git");
            git(root, &args.iter().map(String::as_str).collect::<Vec<_>>());
        } else {
            write_files(root, opt(step, "write"));
        }
    }
}

/// A folder in `/tmp` whose name has one length on every machine, removed with it.
pub struct ProjectDir(pub String);

impl ProjectDir {
    pub fn new() -> Self {
        // A Windows drive has no /tmp of its own.
        let _ = std::fs::create_dir_all("/tmp");
        for n in 0..1_000_000 {
            let path = format!("/tmp/w8g-{:06}", (std::process::id() * 100 + n) % 1_000_000);
            if std::fs::create_dir(&path).is_ok() {
                return Self(path);
            }
        }
        panic!("no free project folder");
    }
}

impl Drop for ProjectDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
