//! The inbound message pipeline: `wireMessageHandler` of `core/bootstrap-wiring.ts` and the
//! multi-agent handler `core/bootstrap.ts` registers, as one handler with the routing step
//! passed in. The two keep their own order of calls.

use std::rc::Rc;

use sb_agent::agents::orchestrator::Orchestrator;
use sb_agent::agents::orchestrator::TaskExecutionContext;
use sb_agent::error::AgentError;
use sb_contracts::AppError;
use sb_contracts::learning::types::TrajectoryReplayContext;
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::channels::channel_messages_interface::IncomingMessage;
use sb_contracts::traits::LearningSink;
use sb_contracts::vault::vault_interface::DevKnowledgeNoteWriter;
use sb_daemon::daemon::heartbeat_loop::HeartbeatLoop;
use sb_daemon::daemon::reporting::digest_reporter::DigestReporter;
use sb_daemon::daemon::reporting::notification_router::NotificationRouter;
use sb_js::json::Value;
use sb_js::JsString;
use sb_learning::learning::pipeline::learning_pipeline::LearningPipeline;
use sb_records::identity::identity_state::IdentityStateManager;
use sb_retrieval::vault::dev_knowledge_writer::{
    CompletionTaskState, CompletionTrajectoryStep, CompletionWriteParams,
    fire_dev_knowledge_completion_note,
};
use sb_contracts::LocalFuture;
use sb_rt::start;
use sb_security::security::user_authorized_paths::extract_user_authorized_paths;
use sb_speech::core::incoming_audio_transcription::IncomingAudioTranscriptionResult;
use sb_tasks::tasks::message_router::MessageRouter;
use sb_verify::agents::autonomy::task_planner::{
    EndTaskParams, StartTaskParams, TaskPlanner, TaskPlannerOptions,
};

use crate::core::channel_activity_registry::ChannelActivityRegistry;

/// What the handler needs of the orchestrator.
pub trait RouteOrchestrator {
    fn seed_user_authorized_paths(&self, chat_id: &str, paths: &[String]);

    fn with_task_execution_context(
        &self,
        context: TaskExecutionContext,
        run: Box<dyn FnOnce() -> LocalFuture<'static, Result<(), AgentError>>>,
    ) -> LocalFuture<'static, Result<(), AgentError>>;

    fn build_trajectory_replay_context(
        &self,
        params: ReplayParams,
    ) -> LocalFuture<'static, Result<TrajectoryReplayContext, AppError>>;
}

/// The arguments of `buildTrajectoryReplayContext`.
#[derive(Clone, Debug)]
pub struct ReplayParams {
    pub chat_id: String,
    pub user_id: Option<String>,
    pub conversation_id: Option<String>,
    pub channel_type: Option<String>,
    pub since_timestamp: Option<f64>,
    pub task_run_id: Option<String>,
}

impl RouteOrchestrator for Rc<Orchestrator> {
    fn seed_user_authorized_paths(&self, chat_id: &str, paths: &[String]) {
        Orchestrator::seed_user_authorized_paths(self, chat_id, paths);
    }

    fn with_task_execution_context(
        &self,
        context: TaskExecutionContext,
        run: Box<dyn FnOnce() -> LocalFuture<'static, Result<(), AgentError>>>,
    ) -> LocalFuture<'static, Result<(), AgentError>> {
        Box::pin(self.clone().with_task_execution_context(context, run))
    }

    fn build_trajectory_replay_context(
        &self,
        params: ReplayParams,
    ) -> LocalFuture<'static, Result<TrajectoryReplayContext, AppError>> {
        Orchestrator::build_trajectory_replay_context(
            self,
            sb_prompt::agents::orchestrator_trajectory_replay::TrajectoryReplayParams {
                chat_id: params.chat_id,
                user_id: params.user_id,
                conversation_id: params.conversation_id,
                channel_type: params.channel_type,
                since_timestamp: params.since_timestamp,
                task_run_id: params.task_run_id,
            },
        )
    }
}

/// The single-agent routing step, and the two calls the multi-agent path makes.
pub trait RouteRouter {
    fn route(&self, msg: IncomingMessage) -> LocalFuture<'static, Result<(), AppError>>;
    fn pre_route(&self, msg: IncomingMessage) -> LocalFuture<'static, Result<bool, AppError>>;
}

impl RouteRouter for Rc<MessageRouter> {
    fn route(&self, msg: IncomingMessage) -> LocalFuture<'static, Result<(), AppError>> {
        Box::pin(self.clone().route(msg))
    }

    fn pre_route(&self, msg: IncomingMessage) -> LocalFuture<'static, Result<bool, AppError>> {
        Box::pin(self.clone().pre_route(msg))
    }
}

/// `agentManager.routeMessage`.
pub type RouteToAgent = Rc<dyn Fn(IncomingMessage) -> LocalFuture<'static, Result<(), AppError>>>;

/// Where a message goes.
#[derive(Clone)]
pub enum Routing {
    /// Commands and task submission through the message router.
    Single(Rc<dyn RouteRouter>),
    /// Commands and campaign intake first, then the agent manager.
    Agents {
        router: Rc<dyn RouteRouter>,
        route: RouteToAgent,
    },
}

/// `transcribeIncomingAudioMessage(msg, projectPath)`.
pub type Transcribe = Rc<
    dyn Fn(
        IncomingMessage,
        String,
    ) -> LocalFuture<'static, Result<IncomingAudioTranscriptionResult, AppError>>,
>;

/// What binds daemon delivery to a chat.
pub trait ChatBound {
    fn set_chat_id(&self, id: &str);
}

impl ChatBound for NotificationRouter {
    fn set_chat_id(&self, id: &str) {
        NotificationRouter::set_chat_id(self, id);
    }
}

impl ChatBound for DigestReporter {
    fn set_chat_id(&self, id: &str) {
        DigestReporter::set_chat_id(self, id);
    }
}

pub trait UserActivitySink {
    fn on_user_activity(&self, chat_id: &str);
}

impl UserActivitySink for HeartbeatLoop {
    fn on_user_activity(&self, chat_id: &str) {
        HeartbeatLoop::on_user_activity(self, Some(chat_id));
    }
}

/// What a route-level planner asks of the learning pipeline.
pub trait RoutePipeline {
    fn sink(&self) -> Rc<dyn LearningSink>;
    fn trajectory_level_credit(&self) -> bool;
}

impl RoutePipeline for Rc<LearningPipeline> {
    fn sink(&self) -> Rc<dyn LearningSink> {
        self.clone()
    }

    fn trajectory_level_credit(&self) -> bool {
        self.is_trajectory_level_credit_enabled()
    }
}

/// Everything a handler is wired to.
pub struct MessageHandlerParts {
    pub routing: Routing,
    pub transcribe: Transcribe,
    pub orchestrator: Rc<dyn RouteOrchestrator>,
    pub learning_pipeline: Option<Rc<dyn RoutePipeline>>,
    pub project_path: String,
    pub identity_manager: Option<Rc<std::cell::RefCell<IdentityStateManager>>>,
    pub heartbeat_loop: Option<Rc<dyn UserActivitySink>>,
    pub activity_registry: Option<Rc<ChannelActivityRegistry>>,
    pub channel_type: Option<String>,
    pub notification_router: Option<Rc<dyn ChatBound>>,
    pub digest_reporter: Option<Rc<dyn ChatBound>>,
    pub dev_knowledge_note_writer: Option<Rc<dyn DevKnowledgeNoteWriter>>,
}

struct Handler {
    parts: MessageHandlerParts,
    channel: Rc<dyn IChannelAdapter>,
}

fn agent_error(error: AgentError) -> AppError {
    error.into_app_error()
}

pub fn wire_message_handler(channel: Rc<dyn IChannelAdapter>, parts: MessageHandlerParts) {
    let handler = Rc::new(Handler {
        parts,
        channel: channel.clone(),
    });
    channel.on_message(Rc::new(move |msg| Box::pin(handle(handler.clone(), msg))));
}

impl Handler {
    fn seed(&self, msg: &IncomingMessage) -> Result<(), AppError> {
        let paths = extract_user_authorized_paths(&msg.text.to_string_lossy())
            .map_err(|e| agent_error(AgentError::from(e)))?;
        self.parts
            .orchestrator
            .seed_user_authorized_paths(&msg.chat_id, &paths);
        Ok(())
    }

    /// Interrupts consolidation on user activity, then counts the message for the identity.
    fn note_activity(&self, msg: &IncomingMessage) {
        if let Some(heartbeat) = &self.parts.heartbeat_loop {
            heartbeat.on_user_activity(&msg.chat_id);
        }
        if let Some(identity) = &self.parts.identity_manager {
            let mut identity = identity.borrow_mut();
            identity.record_activity();
            identity.increment_messages();
        }
    }

    fn start_planner(&self, msg: &IncomingMessage) -> Result<TaskPlanner, AppError> {
        let mut planner = TaskPlanner::new(TaskPlannerOptions::default());
        planner.start_task(StartTaskParams {
            // `chatId ?? generateSessionId()`: a chat id is always there, if empty.
            session_id: msg.chat_id.clone(),
            chat_id: Some(msg.chat_id.clone()),
            // Replay retrieval reads a trajectory back only for its owner.
            user_id: Some(msg.user_id.clone()),
            project_id: Some(self.parts.project_path.clone()),
            task_description: msg.text.slice(0, Some(200)),
            learning_pipeline: self.parts.learning_pipeline.as_ref().map(|p| p.sink()),
        })?;
        Ok(planner)
    }
}

async fn handle(handler: Rc<Handler>, msg: IncomingMessage) -> Result<(), AppError> {
    let parts = &handler.parts;
    let audio = (parts.transcribe)(msg.clone(), parts.project_path.clone());
    let audio = start(audio).await?;
    if audio.should_drop {
        if let Some(warning) = audio.user_warning.filter(|w| !w.is_empty()) {
            handler
                .channel
                .send_text(&msg.chat_id, &JsString::from(warning.as_str()))
                .await?;
        }
        return Ok(());
    }
    let msg = audio.message;
    let multi = matches!(parts.routing, Routing::Agents { .. });

    // Bind daemon notification and digest delivery to the first real inbound chat.
    if !msg.chat_id.is_empty() {
        if let Some(router) = &parts.notification_router {
            router.set_chat_id(&msg.chat_id);
        }
        if let Some(digest) = &parts.digest_reporter {
            digest.set_chat_id(&msg.chat_id);
        }
    }

    if let Some(registry) = &parts.activity_registry
        && let Some(channel_type) = &parts.channel_type
        && (multi || !channel_type.is_empty())
    {
        registry.record_activity(channel_type, &msg.chat_id);
    }

    // The multi-agent handler remembers the named paths first; the single one after the planner.
    if multi {
        handler.seed(&msg)?;
    }
    handler.note_activity(&msg);
    if let Routing::Agents { router, .. } = &parts.routing
        && router.pre_route(msg.clone()).await?
    {
        return Ok(());
    }

    // One planner per message: a shared one is reset by every start.
    let planner = Rc::new(std::cell::RefCell::new(handler.start_planner(&msg)?));
    let task_run_id = planner.borrow().get_task_run_id().map(str::to_owned);
    if !multi {
        // Remembered before routing, on every channel wired through this handler.
        handler.seed(&msg)?;
    }

    let context = TaskExecutionContext {
        chat_id: msg.chat_id.clone(),
        conversation_id: msg.conversation_id.clone(),
        user_id: Some(msg.user_id.clone()),
        task_run_id: task_run_id.clone(),
        ..TaskExecutionContext::default()
    };
    let run = run_route(handler.clone(), msg, planner, task_run_id);
    parts
        .orchestrator
        .with_task_execution_context(context, Box::new(move || Box::pin(run)))
        .await
        .map_err(agent_error)
}

/// The routing inside the task context, with the task's record closed however it ends.
async fn run_route(
    handler: Rc<Handler>,
    msg: IncomingMessage,
    planner: Rc<std::cell::RefCell<TaskPlanner>>,
    task_run_id: Option<String>,
) -> Result<(), AgentError> {
    let parts = &handler.parts;
    let routed: Result<(), AppError> = match &parts.routing {
        Routing::Single(router) => router.route(msg.clone()).await,
        Routing::Agents { route, .. } => route(msg.clone()).await,
    };
    let failure = routed.as_ref().err().map(|e| e.message.clone());

    if planner.borrow().is_active() {
        let params = ReplayParams {
            chat_id: msg.chat_id.clone(),
            user_id: Some(msg.user_id.clone()),
            conversation_id: msg.conversation_id.clone(),
            channel_type: Some(msg.channel_type.as_str().to_owned()),
            since_timestamp: planner.borrow().get_task_started_at(),
            task_run_id: task_run_id.clone(),
        };
        let replay = parts.orchestrator.build_trajectory_replay_context(params);
        let replay = start(replay).await?;
        let mut planner = planner.borrow_mut();
        planner.attach_replay_context(Some(&replay));
        // The write-back is fired before the task's record is torn down, and never awaited.
        let state = planner.get_state();
        let steps = planner
            .get_trajectory_steps()
            .iter()
            .map(|step| CompletionTrajectoryStep {
                tool_name: step.tool_name.clone(),
                input: Some(Value::Object(step.input.clone())),
            })
            .collect();
        let failed = failure.is_some();
        fire_dev_knowledge_completion_note(
            parts.dev_knowledge_note_writer.clone(),
            CompletionWriteParams {
                goal: msg.text.clone(),
                success: !failed,
                reason: failure.as_deref().map(JsString::from),
                task_run_id: task_run_id.as_deref().map(JsString::from),
                state: CompletionTaskState {
                    iterations_used: f64::from(state.iterations_used),
                    mutations_since_verify: f64::from(state.mutations_since_verify),
                    error_history: state.error_history,
                },
                steps,
                error_count: f64::from(u8::from(failed)),
                logger: None,
            },
        );
        planner.end_task(EndTaskParams {
            success: !failed,
            final_output: failure.as_deref().map(JsString::from),
            had_errors: failed,
            error_count: f64::from(u8::from(failed)),
            applied_instinct_ids: None,
            // With trajectory-level credit the in-run trigger is the one writer.
            suppress_trajectory_record: parts
                .learning_pipeline
                .as_ref()
                .is_some_and(|p| p.trajectory_level_credit()),
        })?;
    }
    routed.map_err(AgentError::from)
}
