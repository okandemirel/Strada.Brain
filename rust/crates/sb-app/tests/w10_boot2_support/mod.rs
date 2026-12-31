//! Fakes the boot wiring tests share: a channel, a router, an orchestrator that records.

#![allow(dead_code, clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_agent::agents::orchestrator::TaskExecutionContext;
use sb_agent::error::AgentError;
use sb_app::core::bootstrap_wiring::message_handler::{
    ChatBound, ReplayParams, RouteOrchestrator, RoutePipeline, RouteRouter, Transcribe,
    UserActivitySink,
};
use sb_contracts::channels::channel_core_interface::{
    IChannelCore, IChannelReceiver, IChannelSender, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{Channel, IChannelAdapter};
use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
use sb_contracts::learning::types::TrajectoryReplayContext;
use sb_contracts::traits::{
    LearningSink, LearningSinkObserveCorrectionParams, LearningSinkRecordTrajectoryParams,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_rt::{Task, yield_now};
use sb_speech::core::incoming_audio_transcription::IncomingAudioTranscriptionResult;

/// Runs a test on the kernel, with a logger that writes to a temporary file.
pub fn run(test: impl Future<Output = ()> + 'static) {
    static LOGGER: std::sync::Once = std::sync::Once::new();
    LOGGER.call_once(|| {
        let path = std::env::temp_dir().join(format!("w10-boot2-{}.log", std::process::id()));
        sb_log::logger::create_logger("error", &path.to_string_lossy()).unwrap();
    });
    sb_rt::run(test).unwrap();
}

pub type Calls = Rc<RefCell<Vec<String>>>;

#[derive(Default)]
pub struct FakeChannel {
    pub handlers: RefCell<Vec<MessageHandler>>,
    pub calls: Calls,
}

impl FakeChannel {
    pub fn emit(&self, msg: IncomingMessage) -> LocalFuture<'static, Result<(), AppError>> {
        let handler = self.handlers.borrow()[0].clone();
        handler(msg)
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelCore for FakeChannel {
    fn name(&self) -> String {
        "test".to_owned()
    }

    async fn connect(&self) -> Result<(), AppError> {
        Ok(())
    }

    async fn disconnect(&self) -> Result<(), AppError> {
        self.calls
            .borrow_mut()
            .push("channel.disconnect".to_owned());
        Ok(())
    }

    fn is_healthy(&self) -> bool {
        true
    }
}

impl IChannelReceiver for FakeChannel {
    fn on_message(&self, handler: MessageHandler) {
        self.handlers.borrow_mut().push(handler);
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for FakeChannel {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.calls
            .borrow_mut()
            .push(format!("sendText:{chat_id}:{}", text.to_string_lossy()));
        Ok(())
    }

    async fn send_markdown(
        &self,
        _chat_id: &str,
        _markdown: &JsString,
        _options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

impl Channel for FakeChannel {}
impl IChannelAdapter for FakeChannel {}

pub fn message(chat_id: &str, user_id: &str, text: &str) -> IncomingMessage {
    IncomingMessage {
        channel_type: ChannelType::Cli,
        chat_id: chat_id.to_owned(),
        conversation_id: None,
        monitor_scope: None,
        user_id: user_id.to_owned(),
        text: JsString::from(text),
        attachments: None,
        reply_to: None,
        reply_token: None,
        timestamp: 0.0,
    }
}

/// The transcription that changes nothing.
pub fn pass_through() -> Transcribe {
    Rc::new(|message, _| {
        Box::pin(async move {
            Ok(IncomingAudioTranscriptionResult {
                message,
                should_drop: false,
                user_warning: None,
            })
        })
    })
}

pub fn drop_with_warning(warning: Option<&'static str>) -> Transcribe {
    Rc::new(move |message, _| {
        Box::pin(async move {
            Ok(IncomingAudioTranscriptionResult {
                message,
                should_drop: true,
                user_warning: warning.map(str::to_owned),
            })
        })
    })
}

/// A router whose `route` of a chat waits for its gate, when it has one.
#[derive(Default)]
pub struct FakeRouter {
    pub calls: Calls,
    pub fail: RefCell<Option<String>>,
    pub pre_routed: bool,
    pub gates: RefCell<Vec<(String, Task<()>)>>,
}

impl RouteRouter for FakeRouter {
    fn route(&self, msg: IncomingMessage) -> LocalFuture<'static, Result<(), AppError>> {
        self.calls.borrow_mut().push(format!(
            "route:{}:{}",
            msg.chat_id,
            msg.text.to_string_lossy()
        ));
        let failure = self.fail.borrow_mut().take();
        let gate = self
            .gates
            .borrow()
            .iter()
            .find(|(chat, _)| *chat == msg.chat_id)
            .map(|(_, gate)| gate.clone());
        Box::pin(async move {
            if let Some(gate) = gate {
                gate.await;
            }
            match failure {
                Some(message) => Err(AppError::new(message)),
                None => Ok(()),
            }
        })
    }

    fn pre_route(&self, msg: IncomingMessage) -> LocalFuture<'static, Result<bool, AppError>> {
        self.calls
            .borrow_mut()
            .push(format!("preRoute:{}", msg.chat_id));
        let handled = self.pre_routed;
        Box::pin(async move { Ok(handled) })
    }
}

#[derive(Default)]
pub struct FakeOrchestrator {
    pub calls: Calls,
}

impl RouteOrchestrator for FakeOrchestrator {
    fn seed_user_authorized_paths(&self, chat_id: &str, paths: &[String]) {
        self.calls
            .borrow_mut()
            .push(format!("seed:{chat_id}:{}", paths.len()));
    }

    fn with_task_execution_context(
        &self,
        context: TaskExecutionContext,
        run: Box<dyn FnOnce() -> LocalFuture<'static, Result<(), AgentError>>>,
    ) -> LocalFuture<'static, Result<(), AgentError>> {
        self.calls
            .borrow_mut()
            .push(format!("context:{}", context.chat_id));
        run()
    }

    fn build_trajectory_replay_context(
        &self,
        params: ReplayParams,
    ) -> LocalFuture<'static, Result<TrajectoryReplayContext, AppError>> {
        self.calls
            .borrow_mut()
            .push(format!("replay:{}", params.chat_id));
        Box::pin(async move {
            yield_now().await;
            Ok(TrajectoryReplayContext::default())
        })
    }
}

/// The chat, the description and the success of one recorded trajectory.
pub type Recorded = (Option<String>, String, bool);

/// A pipeline that keeps what a planner records.
#[derive(Default)]
pub struct FakePipeline {
    pub recorded: Rc<RefCell<Vec<Recorded>>>,
    pub credit: bool,
}

#[async_trait::async_trait(?Send)]
impl LearningSink for FakePipeline {
    async fn observe_correction(
        &self,
        _params: LearningSinkObserveCorrectionParams,
    ) -> Result<(), AppError> {
        Ok(())
    }

    fn record_trajectory(
        &self,
        params: LearningSinkRecordTrajectoryParams,
    ) -> Result<(), AppError> {
        self.recorded.borrow_mut().push((
            params.chat_id.clone(),
            params.task_description.clone(),
            params.outcome.success,
        ));
        Ok(())
    }
}

pub struct Pipeline(pub Rc<FakePipeline>);

impl RoutePipeline for Pipeline {
    fn sink(&self) -> Rc<dyn LearningSink> {
        self.0.clone()
    }

    fn trajectory_level_credit(&self) -> bool {
        self.0.credit
    }
}

#[derive(Default)]
pub struct Recorder(pub Calls);

impl UserActivitySink for Recorder {
    fn on_user_activity(&self, chat_id: &str) {
        self.0.borrow_mut().push(format!("heartbeat:{chat_id}"));
    }
}

pub struct Bound(pub &'static str, pub Calls);

impl ChatBound for Bound {
    fn set_chat_id(&self, id: &str) {
        self.1.borrow_mut().push(format!("{}:{id}", self.0));
    }
}
