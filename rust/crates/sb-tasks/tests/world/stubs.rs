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
use sb_contracts::tasks::types::{
    Task, TaskCancelReason, TaskCommand, TaskProgressUpdate, TaskStatus,
};
use sb_contracts::traits::{CampaignControl, CommandGate};
use sb_js::JsString;
use sb_js::json::Value;
use sb_rt::AbortSignal;
use sb_tasks::tasks::heartbeat_loop_ref::{AutonomousOverride, DaemonStatus, HeartbeatLoopRef};
use sb_tasks::tasks::message_router::MessageRouter;
use sb_tasks::tasks::progress_reporter::ProgressReporter;
use sb_tasks::tasks::task_manager::{SubmitOptions, TaskManager};

use crate::common::{arr, opt, strings, text};
use crate::world::summary;

/// The calls of the operation under way.
pub type Trace = Rc<RefCell<Vec<Value>>>;

pub fn push(trace: &Trace, entry: Vec<Value>) {
    trace.borrow_mut().push(entry.into());
}

fn nullable(value: Option<String>) -> Value {
    value.map_or(Value::Null, |v| v.as_str().into())
}

/// What a listener or a stub does by itself when `on` comes by, as often as it has turns left.
struct Reaction {
    on: String,
    act: String,
    times: Cell<f64>,
}

#[derive(Default)]
pub struct Reactions {
    trace: Trace,
    all: Vec<Reaction>,
    pub created: Rc<RefCell<Vec<String>>>,
    pub manager: RefCell<Weak<TaskManager>>,
    pub router: RefCell<Weak<MessageRouter>>,
    pub reporter: RefCell<Weak<ProgressReporter>>,
}

impl Reactions {
    pub fn new(trace: Trace, setup: &Value) -> Self {
        let all = arr(setup, "react")
            .iter()
            .map(|r| Reaction {
                on: text(r, "on").to_string(),
                act: text(r, "do").to_string(),
                times: Cell::new(opt(r, "times").and_then(Value::as_number).unwrap_or(1.0)),
            })
            .collect();
        Reactions {
            trace,
            all,
            ..Reactions::default()
        }
    }

    pub fn to(&self, on: &str, about: Option<&str>) -> Result<(), AppError> {
        for reaction in &self.all {
            if reaction.on != on || reaction.times.get() <= 0.0 {
                continue;
            }
            reaction.times.set(reaction.times.get() - 1.0);
            let first = self.created.borrow().first().cloned();
            let id = about
                .map(str::to_owned)
                .or(first)
                .unwrap_or_else(|| "task_missing".to_owned());
            push(
                &self.trace,
                vec!["react".into(), reaction.act.as_str().into()],
            );
            let manager = self.manager.borrow().upgrade().unwrap();
            let line = JsString::from("reacted");
            let done = match reaction.act.as_str() {
                "cancel" => manager.cancel(&id, None).map(drop),
                "stop" => manager.cancel(&id, Some(TaskCancelReason::User)).map(drop),
                "pause" => manager.pause_task(&id).map(drop),
                "resume" => manager.resume_task(&id).map(drop),
                "retry" => manager.retry_task(&id).map(drop),
                "complete" => manager.complete(&id, &line),
                "fail" => manager.fail(&id, &line),
                "block" => manager.block(&id, &line),
                "notice" => manager.append_task_notice(&id, &line),
                "progress" => manager.add_progress(&id, &TaskProgressUpdate::Text(line)),
                "executing" => manager.update_status(&id, TaskStatus::Executing),
                "setAside" => manager.set_aside_blocked(&id),
                "submit" => manager
                    .submit("c1", "web", &line, SubmitOptions::default())
                    .map(drop),
                "shutdown" => manager.fail_active_tasks_on_shutdown(None),
                "disposeRouter" => {
                    self.router.borrow().upgrade().unwrap().dispose();
                    Ok(())
                }
                "disposeReporter" => {
                    self.reporter.borrow().upgrade().unwrap().dispose();
                    Ok(())
                }
                other => panic!("unknown reaction {other}"),
            };
            done.map_err(sb_tasks::Error::into_app)?;
        }
        Ok(())
    }
}

pub struct Executor {
    pub trace: Trace,
    pub reactions: Rc<Reactions>,
    /// "pause" and "resume" throw.
    pub failing: HashSet<String>,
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
        let reactions = self.reactions.clone();
        signal.add_listener(move |_| {
            push(&trace, vec!["abort".into(), id.as_str().into()]);
            if let Err(error) = reactions.to("abort", Some(&id)) {
                push(
                    &trace,
                    vec!["reaction threw".into(), error.message.as_str().into()],
                );
            }
            Ok(())
        });
        self.reactions.to("enqueue", Some(&task.id))?;
        if self.throws.get() > 0 {
            self.throws.set(self.throws.get() - 1);
            let manager = self.reactions.manager.borrow().upgrade().unwrap();
            manager
                .fail(&task.id, &"Task queue is full".into())
                .unwrap();
            return Err(AppError::new("Task queue is full"));
        }
        Ok(())
    }

    fn pause_conversation(&self, key: &str) -> Result<(), AppError> {
        push(&self.trace, vec!["pauseConversation".into(), key.into()]);
        if self.failing.contains("pause") {
            return Err(AppError::new("no pause"));
        }
        Ok(())
    }

    fn resume_conversation(&self, key: &str) -> Result<(), AppError> {
        push(&self.trace, vec!["resumeConversation".into(), key.into()]);
        if self.failing.contains("resume") {
            return Err(AppError::new("no resume"));
        }
        Ok(())
    }

    fn is_conversation_paused(&self, _key: &str) -> Result<bool, AppError> {
        Ok(false)
    }
}

pub struct Stub {
    pub trace: Trace,
    pub reactions: Rc<Reactions>,
    /// How long a call takes: microtasks, then milliseconds.
    pub ticks: Cell<f64>,
    pub ms: Cell<f64>,
    pub system: bool,
    pub rich: bool,
    pub stream: bool,
    pub no_stream_id: bool,
    pub failing: RefCell<HashSet<String>>,
    pub streams: Cell<u32>,
}

impl Stub {
    async fn call(&self, method: &str, args: Vec<Value>) -> Result<(), AppError> {
        let mut entry = vec![Value::from(method)];
        entry.extend(args);
        push(&self.trace, entry);
        self.reactions.to(method, None)?;
        for _ in 0..self.ticks.get() as u32 {
            sb_rt::yield_now().await;
        }
        if self.ms.get() > 0.0 {
            sb_rt::sleep(self.ms.get()).await;
        }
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
            .await
    }

    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        let mut args: Vec<Value> = vec![chat_id.into(), markdown.clone().into()];
        args.extend(options.map(markdown_options));
        self.call("sendMarkdown", args).await
    }

    fn send_system_message<'a>(
        &'a self,
        chat_id: &'a str,
        text: &'a JsString,
    ) -> Option<LocalFuture<'a, Result<(), AppError>>> {
        self.system.then(|| {
            let args = vec![chat_id.into(), text.clone().into()];
            Box::pin(self.call("sendSystemMessage", args)) as LocalFuture<'a, Result<(), AppError>>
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
        self.call("typing", vec![chat_id.into()]).await
    }
    async fn send_attachment(&self, _: &str, _: Attachment) -> Result<(), AppError> {
        self.call("attachment", Vec::new()).await
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelStreaming for Stub {
    async fn start_streaming_message(&self, chat_id: &str) -> Result<Option<String>, AppError> {
        let call = self.call("startStream", vec![chat_id.into()]).await;
        // The twin awaits the call inside an async function of its own.
        sb_rt::yield_now().await;
        call?;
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
        .await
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
        .await
    }
}

#[derive(Default)]
pub struct Handler {
    pub trace: Trace,
    pub reactions: Rc<Reactions>,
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
        self.reactions.to("command", None)?;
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
        _: Vec<JsString>,
    ) -> Result<bool, AppError> {
        Ok(true)
    }

    async fn handle(
        &self,
        chat_id: String,
        command: TaskCommand,
        args: Vec<JsString>,
        user_id: Option<String>,
        channel_type: Option<String>,
    ) -> Result<(), AppError> {
        let args = args.iter().map(JsString::to_string_lossy).collect();
        self.command(chat_id, command.as_str(), args, user_id, channel_type)
    }

    async fn handle_object_member(
        &self,
        chat_id: String,
        member: &'static str,
        args: Vec<JsString>,
        user_id: Option<String>,
        channel_type: Option<String>,
    ) -> Result<(), AppError> {
        // The original hands the object's own member on; JSON writes a function as nothing.
        let args = args.iter().map(JsString::to_string_lossy).collect();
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
        self.reactions.to("probe", None)?;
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
    pub follow_throws: Cell<bool>,
}

#[async_trait::async_trait(?Send)]
impl CampaignControl for Campaign {
    fn follow_requester(&self, msg: IncomingMessage) -> Result<(), AppError> {
        push(
            &self.trace,
            vec!["followRequester".into(), msg.chat_id.as_str().into()],
        );
        if self.follow_throws.get() {
            return Err(AppError::new("follow failed"));
        }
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
    fn start(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn stop(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn is_running(&self) -> bool {
        true
    }
    fn get_daemon_status(&self) -> Result<DaemonStatus, AppError> {
        Ok(DaemonStatus {
            running: true,
            interval_ms: 0.0,
            trigger_count: 0.0,
            last_tick: None,
        })
    }
    fn get_security_policy(&self) -> Option<Rc<dyn AutonomousOverride>> {
        Some(Rc::new(Policy(self.0.clone())))
    }
}
