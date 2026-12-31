//! `gate()`: the gate's own edges, with the run's context set the way the runner sets it.

use std::cell::Cell;
use std::ops::Deref;
use std::rc::Rc;

use sb_agent::agents::orchestrator::TaskExecutionContext;
use sb_contracts::AppError;
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_js::json::Value;
use sb_rt::AbortSignal;
use sb_tasks::tasks::autonomous_command::{AutonomousCommandDeps, run_autonomous_command};
use sb_turn::agents::orchestrator_intervention_pipeline::deps::{
    ToolExecutionMode, ToolExecutionOptions,
};
use sb_turn::agents::orchestrator_write_gate::note_waiting_person;

use super::*;

/// `{ path }` as the lease of a call.
struct Lease(String);

#[async_trait::async_trait(?Send)]
impl WorkspaceLease for Lease {
    fn id(&self) -> String {
        "lease".to_owned()
    }
    fn kind(&self) -> WorkspaceLeaseKind {
        WorkspaceLeaseKind::TempCopy
    }
    fn source_root(&self) -> String {
        String::new()
    }
    fn lease_root(&self) -> String {
        self.0.clone()
    }
    fn path(&self) -> String {
        self.0.clone()
    }
    fn label(&self) -> Option<String> {
        None
    }
    fn worker_id(&self) -> Option<String> {
        None
    }
    fn created_at(&self) -> f64 {
        0.0
    }
    async fn commit(&self) -> Result<WorkspaceCommitResult, AppError> {
        Err(AppError::new("no commit here"))
    }
    async fn release(&self) -> Result<(), AppError> {
        Ok(())
    }
}

#[derive(Default, Clone)]
pub struct Extra {
    pub mode: Option<ToolExecutionMode>,
    pub signal: Option<AbortSignal>,
    pub run_id: Option<String>,
    pub workspace_lease: Option<String>,
}

impl Extra {
    pub fn run(id: &str) -> Self {
        Extra {
            run_id: Some(id.to_owned()),
            ..Extra::default()
        }
    }

    pub fn delegated(run_id: String) -> Self {
        Extra {
            mode: Some(ToolExecutionMode::Delegated),
            run_id: Some(run_id),
            ..Extra::default()
        }
    }

    pub fn leased(path: &str) -> Self {
        Extra {
            workspace_lease: Some(path.to_owned()),
            ..Extra::default()
        }
    }
}

#[derive(Default)]
pub struct GateOptions {
    pub setup: Setup,
    pub committed: Vec<String>,
}

pub struct Gate {
    pub run: Run,
    pub task_run_id: String,
}

impl Deref for Gate {
    type Target = Run;
    fn deref(&self) -> &Run {
        &self.run
    }
}

pub fn gate(options: GateOptions) -> Gate {
    let run = setup(options.setup);
    // Here the model is only asked to review shell commands, and it lets them through.
    run.model.reviewing.set(true);
    if !options.committed.is_empty() {
        commit(&run.dir, &options.committed);
    }
    let task_run_id = new_task(&run, SENDER);
    Gate { run, task_run_id }
}

/// `/autonomous` with these arguments: every text it sends.
pub async fn autonomous(r: &Gate, args: Vec<String>, user: String) -> Vec<String> {
    let before = r.channel.sent_text.borrow().len();
    let deps = AutonomousCommandDeps {
        channel: r.channel.clone(),
        dm_policy: None,
        user_profile_store: None,
        identity_key: "key".to_owned(),
        default_enabled: false,
        default_hours: 24.0,
        heartbeat_loop: None,
        chat_work: r.chat_work.clone(),
    };
    run_autonomous_command(Rc::new(deps), CHAT.to_owned(), args, Some(user))
        .await
        .unwrap();
    let sent = r.channel.sent_text.borrow();
    sent[before..]
        .iter()
        .map(|(_, said)| said.clone())
        .collect()
}

pub fn answered(answer: &str) -> Setup {
    Setup {
        answer: Some(answering(answer)),
        ..Setup::default()
    }
}

/// A chat request's task row, as the router leaves it.
fn new_task(run: &Run, user: &str) -> String {
    thread_local! {
        static NEXT: Cell<u32> = const { Cell::new(0) };
    }
    NEXT.set(NEXT.get() + 1);
    let id = format!("task_gate_{}", NEXT.get());
    let now = sb_rt::date_now();
    run.storage
        .save(&Task {
            id: id.clone(),
            chat_id: CHAT.to_owned(),
            channel_type: "telegram".to_owned(),
            conversation_id: None,
            monitor_scope: None,
            user_id: Some(user.to_owned()),
            goal_root_id: None,
            agent_id: None,
            campaign_id: None,
            title: js("gate"),
            status: TaskStatus::Executing,
            prompt: js("gate"),
            result: None,
            verification: None,
            error: None,
            progress: Vec::new(),
            created_at: now,
            updated_at: now,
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
            estimated_cost_usd: None,
        })
        .unwrap();
    note_waiting_person(&run.chat_work, &id, None, None, Some(user)).unwrap();
    id
}

impl Gate {
    pub fn task(&self, user: &str) -> String {
        new_task(&self.run, user)
    }

    /// A copy of `file_delete` under another name, sharing its count.
    pub fn delete_copy(&self, name: &str) -> Stub {
        Stub::answering(name, "deleted", self.run.deletes.clone())
    }

    pub fn add(&self, tool: Rc<dyn ITool>) {
        self.run.orch.add_tool(tool, None).unwrap();
    }

    /// Tools the run holds beside `file_delete`: a batch or a chain reaches only those.
    pub fn holds(&self, names: &[&str]) {
        for name in names {
            self.add(Rc::new(self.delete_copy(name)));
        }
    }

    /// A file that is there before the call and that nothing keeps a copy of.
    pub fn existing(&self, path: &str) -> String {
        put(&self.run.dir, path, "before\n")
    }

    /// A call of a tool the run already holds under this name, or gets a copy of `file_delete`
    /// for.
    pub async fn call(&self, name: &str, input: Value, extra: Extra) -> ToolResult {
        if name != "file_delete" {
            self.add(Rc::new(self.delete_copy(name)));
        }
        self.invoke(name, input, extra).await
    }

    /// The same with the tool the case brings.
    pub async fn call_with(&self, tool: Rc<dyn ITool>, input: Value, extra: Extra) -> ToolResult {
        let name = tool.name();
        self.add(tool);
        self.invoke(&name, input, extra).await
    }

    /// A call of a tool the run already holds.
    pub async fn invoke(&self, name: &str, input: Value, extra: Extra) -> ToolResult {
        let context = TaskExecutionContext {
            chat_id: CHAT.to_owned(),
            task_run_id: Some(extra.run_id.unwrap_or_else(|| self.task_run_id.clone())),
            identity_key: Some(SENDER.to_owned()),
            ..TaskExecutionContext::default()
        };
        let options = ToolExecutionOptions {
            mode: Some(extra.mode.unwrap_or(ToolExecutionMode::Background)),
            signal: extra.signal,
            workspace_lease: extra
                .workspace_lease
                .map(|path| Rc::new(Lease(path)) as Rc<dyn WorkspaceLease>),
            ..ToolExecutionOptions::default()
        };
        let calls = vec![tool_call("tc", name, input)];
        let orch = self.run.orch.clone();
        let inner = self.run.orch.clone();
        let mut results = sb_rt::start(orch.with_task_execution_context(context, move || {
            let running = inner.execute_tool_calls_for_tests(CHAT, calls, options);
            async move { Ok(running.await.map_err(|e| e.message)) }
        }))
        .await
        .unwrap()
        .unwrap();
        results.remove(0)
    }
}
