//! The stubs the scenarios run against: executor, channel, command handler, campaign, heartbeat
//! loop. Each records what it is called with, as its twin in `record-world.ts` does.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};

use sb_contracts::AppError;
use sb_contracts::LocalFuture;
use sb_contracts::channels::channel_core_interface::{
    IChannelCore, IChannelReceiver, IChannelRichMessaging, IChannelSender, IChannelStreaming,
    MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{Channel, IChannelAdapter};
use sb_contracts::channels::channel_messages_interface::{Attachment, IncomingMessage};
use sb_contracts::tasks::orchestrator_contract::{IBackgroundExecutor, ProgressSink};
use sb_contracts::tasks::types::{Task, TaskCommand};
use sb_contracts::traits::{CampaignControl, CommandGate};
use sb_js::JsString;
use sb_js::json::Value;
use sb_rt::AbortSignal;
use sb_tasks::tasks::heartbeat_loop_ref::{AutonomousOverride, DaemonStatus, HeartbeatLoopRef};
use sb_tasks::tasks::task_manager::TaskManager;

use crate::common::strings;
use crate::world::summary;

/// The calls of the operation under way.
pub type Trace = Rc<RefCell<Vec<Value>>>;

pub fn push(trace: &Trace, entry: Vec<Value>) {
    trace.borrow_mut().push(entry.into());
}

fn nullable(value: Option<String>) -> Value {
    value.map_or(Value::Null, |v| v.as_str().into())
}

pub struct Executor {
    pub trace: Trace,
    pub manager: RefCell<Weak<TaskManager>>,
    pub sinks: RefCell<HashMap<String, ProgressSink>>,
    pub throws: Cell<u32>,
}

impl IBackgroundExecutor for Executor {
    fn enqueue(
        &self,
        task: Task,
        signal: AbortSignal,
        on_progress: ProgressSink,
    ) -> Result<(), AppError> {
        push(&self.trace, vec!["enqueue".into(), summary(&task)]);
        self.sinks.borrow_mut().insert(task.id.clone(), on_progress);
        let trace = self.trace.clone();
        let id = task.id.clone();
        signal.add_listener(move |_| {
            push(&trace, vec!["abort".into(), id.as_str().into()]);
            Ok(())
        });
        if self.throws.get() > 0 {
            self.throws.set(self.throws.get() - 1);
            let manager = self.manager.borrow().upgrade().unwrap();
            manager
                .fail(&task.id, &"Task queue is full".into())
                .unwrap();
            return Err(AppError::new("Task queue is full"));
        }
        Ok(())
    }

    fn pause_conversation(&self, key: &str) -> Result<(), AppError> {
        push(&self.trace, vec!["pauseConversation".into(), key.into()]);
        Ok(())
    }

    fn resume_conversation(&self, key: &str) -> Result<(), AppError> {
        push(&self.trace, vec!["resumeConversation".into(), key.into()]);
        Ok(())
    }

    fn is_conversation_paused(&self, _key: &str) -> Result<bool, AppError> {
        Ok(false)
    }
}

pub struct Stub {
    pub trace: Trace,
    pub system: bool,
    pub rich: bool,
    pub stream: bool,
    pub no_stream_id: bool,
    pub failing: RefCell<HashSet<String>>,
    pub streams: Cell<u32>,
}

impl Stub {
    fn call(&self, method: &str, args: Vec<Value>) -> Result<(), AppError> {
        let mut entry = vec![Value::from(method)];
        entry.extend(args);
        push(&self.trace, entry);
        if self.failing.borrow().contains(method) {
            return Err(AppError::new(format!("{method} failed")));
        }
        Ok(())
    }
}

fn markdown_options(options: SendMarkdownOptions) -> Value {
    let mut outer = sb_js::json::Object::new();
    if let Some(a) = options.response_attribution {
        let mut inner = sb_js::json::Object::new();
        let ids: Vec<Value> = a.instinct_ids.iter().map(|i| i.as_str().into()).collect();
        inner.insert("instinctIds", ids);
        inner.insert("warnedRules", Vec::<Value>::new());
        if let Some(run) = a.run_id {
            inner.insert("runId", run.as_str());
        }
        if let Some(user) = a.requester_user_id {
            inner.insert("requesterUserId", user.as_str());
        }
        outer.insert("responseAttribution", Value::Object(inner));
    }
    Value::Object(outer)
}

#[async_trait::async_trait(?Send)]
impl IChannelCore for Stub {
    fn name(&self) -> String {
        "stub".to_owned()
    }
    async fn connect(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn disconnect(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn is_healthy(&self) -> bool {
        true
    }
}

impl IChannelReceiver for Stub {
    fn on_message(&self, _handler: MessageHandler) {}
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Stub {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.call("sendText", vec![chat_id.into(), text.clone().into()])
    }

    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        let mut args: Vec<Value> = vec![chat_id.into(), markdown.clone().into()];
        args.extend(options.map(markdown_options));
        self.call("sendMarkdown", args)
    }

    fn send_system_message<'a>(
        &'a self,
        chat_id: &'a str,
        text: &'a JsString,
    ) -> Option<LocalFuture<'a, Result<(), AppError>>> {
        self.system.then(|| {
            let sent = self.call(
                "sendSystemMessage",
                vec![chat_id.into(), text.clone().into()],
            );
            Box::pin(std::future::ready(sent)) as LocalFuture<'a, Result<(), AppError>>
        })
    }
}

impl Channel for Stub {
    fn streaming(&self) -> Option<&dyn IChannelStreaming> {
        self.stream.then_some(self as &dyn IChannelStreaming)
    }
    fn rich_messaging(&self) -> Option<&dyn IChannelRichMessaging> {
        self.rich.then_some(self as &dyn IChannelRichMessaging)
    }
}

impl IChannelAdapter for Stub {}

#[async_trait::async_trait(?Send)]
impl IChannelRichMessaging for Stub {
    async fn send_typing_indicator(&self, chat_id: &str) -> Result<(), AppError> {
        self.call("typing", vec![chat_id.into()])
    }
    async fn send_attachment(&self, _: &str, _: Attachment) -> Result<(), AppError> {
        self.call("attachment", Vec::new())
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelStreaming for Stub {
    async fn start_streaming_message(&self, chat_id: &str) -> Result<Option<String>, AppError> {
        self.call("startStream", vec![chat_id.into()])?;
        if self.no_stream_id {
            return Ok(None);
        }
        self.streams.set(self.streams.get() + 1);
        Ok(Some(format!("s{}", self.streams.get())))
    }

    async fn update_streaming_message(
        &self,
        chat_id: &str,
        stream_id: &str,
        text: &JsString,
    ) -> Result<(), AppError> {
        self.call(
            "updateStream",
            vec![chat_id.into(), stream_id.into(), text.clone().into()],
        )
    }

    async fn finalize_streaming_message(
        &self,
        chat_id: &str,
        stream_id: &str,
        text: &JsString,
    ) -> Result<(), AppError> {
        self.call(
            "finalizeStream",
            vec![chat_id.into(), stream_id.into(), text.clone().into()],
        )
    }
}

#[derive(Default)]
pub struct Handler {
    pub trace: Trace,
    pub handled: Cell<bool>,
    pub throws: Cell<bool>,
    pub handle_throws: Cell<bool>,
}

impl Handler {
    fn command(
        &self,
        chat_id: String,
        command: &str,
        args: Vec<String>,
        user_id: Option<String>,
        channel_type: Option<String>,
    ) -> Result<(), AppError> {
        let args: Vec<JsString> = args.iter().map(|a| a.as_str().into()).collect();
        push(
            &self.trace,
            vec![
                "command".into(),
                chat_id.as_str().into(),
                command.into(),
                strings(&args),
                nullable(user_id),
                nullable(channel_type),
            ],
        );
        if self.handle_throws.get() {
            return Err(AppError::new("command failed"));
        }
        Ok(())
    }
}

#[async_trait::async_trait(?Send)]
impl CommandGate for Handler {
    async fn command_gate(
        &self,
        _: sb_contracts::tasks::command_handler::ChatCaller,
        _: TaskCommand,
        _: Vec<String>,
    ) -> Result<bool, AppError> {
        Ok(true)
    }

    async fn handle(
        &self,
        chat_id: String,
        command: TaskCommand,
        args: Vec<String>,
        user_id: Option<String>,
        channel_type: Option<String>,
    ) -> Result<(), AppError> {
        self.command(chat_id, command.as_str(), args, user_id, channel_type)
    }

    async fn handle_object_member(
        &self,
        chat_id: String,
        member: &'static str,
        args: Vec<String>,
        user_id: Option<String>,
        channel_type: Option<String>,
    ) -> Result<(), AppError> {
        // The original hands the object's own member on; JSON writes a function as nothing.
        self.command(chat_id, member, args, user_id, channel_type)
    }

    async fn try_handle_implicit_recovery(
        &self,
        chat_id: String,
        text: JsString,
        user_id: Option<String>,
        channel_type: Option<String>,
    ) -> Result<bool, AppError> {
        push(
            &self.trace,
            vec![
                "recovery probe".into(),
                chat_id.as_str().into(),
                text.into(),
                nullable(user_id),
                nullable(channel_type),
            ],
        );
        if self.throws.get() {
            return Err(AppError::new("probe failed"));
        }
        Ok(self.handled.get())
    }
}

#[derive(Default)]
pub struct Campaign {
    pub trace: Trace,
    pub handled: Cell<bool>,
    pub throws: Cell<bool>,
}

#[async_trait::async_trait(?Send)]
impl CampaignControl for Campaign {
    fn follow_requester(&self, msg: IncomingMessage) -> Result<(), AppError> {
        push(
            &self.trace,
            vec!["followRequester".into(), msg.chat_id.as_str().into()],
        );
        Ok(())
    }

    async fn try_handle_incoming(&self, msg: IncomingMessage) -> Result<bool, AppError> {
        push(&self.trace, vec!["campaign intake".into(), msg.text.into()]);
        if self.throws.get() {
            return Err(AppError::new("intake failed"));
        }
        Ok(self.handled.get())
    }
}

pub struct Heartbeat(pub Trace);

struct Policy(Trace);

impl AutonomousOverride for Policy {
    fn set_autonomous_override(&self, enabled: bool, expires_at: Option<f64>) {
        let mut entry: Vec<Value> = vec!["override".into(), enabled.into()];
        entry.extend(expires_at.map(Value::from));
        push(&self.0, entry);
    }
}

impl HeartbeatLoopRef for Heartbeat {
    fn start(&self) {}
    fn stop(&self) {}
    fn is_running(&self) -> bool {
        true
    }
    fn get_daemon_status(&self) -> DaemonStatus {
        DaemonStatus {
            running: true,
            interval_ms: 0.0,
            trigger_count: 0.0,
            last_tick: None,
        }
    }
    fn get_security_policy(&self) -> Option<Rc<dyn AutonomousOverride>> {
        Some(Rc::new(Policy(self.0.clone())))
    }
}
