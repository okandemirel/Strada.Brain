//! `delegation-chat-confirmation.test.ts`. A delegated sub-agent writes for the same chat request
//! (ADR-017): its writes are judged, and asked about over the parent's channel, one question at a
//! time. The real `DelegationManager` and orchestrators; only the providers, the channel and the
//! deleting tool are stand-ins.
#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use sb_agent::agents::orchestrator::{
    EngineShell, Orchestrator, OrchestratorOptions, TaskExecutionContext,
};
use sb_agent::error::AgentError;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::AppError;
use sb_contracts::agents::multi::delegation::delegation_types::{
    DelegationConfig, DelegationTypeConfig, ModelTier,
};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, ToolCall,
    ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelInteractive, IChannelSender, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
use sb_contracts::config::subsystem_config_types::DelegationVerbosity;
use sb_contracts::core::event_bus::LearningEvent;
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_engine::agent_core::engine::tool_turn::ToolTurnDeps;
use sb_js::JsString;
use sb_js::json::{Object, Value, parse, stringify};
use sb_log::runtime_paths::Env;
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_orchestrate::agents::multi::agent_budget_tracker::AgentBudgetTracker;
use sb_orchestrate::agents::multi::delegation::delegation_log::DelegationLog;
use sb_orchestrate::agents::multi::delegation::delegation_manager::{
    DelegationManager, DelegationManagerOptions, orchestrator_factory,
};
use sb_orchestrate::agents::multi::delegation::delegation_tool::{
    DelegationParent, DelegationTool,
};
use sb_orchestrate::agents::multi::delegation::swarm_tool::SwarmTool;
use sb_orchestrate::agents::multi::delegation::tier_router::TierRouter;
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_registry::ProviderCredential;
use sb_providers::agents::providers::selection::model_selector::{ActiveInfo, PickedProviders};
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_rt::{Emit, Task, set_timeout};
use sb_security::security::browser_security::FetchBody;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::{
    ToolExecutionMode, ToolExecutionOptions,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::RoutingProviders;
use sb_turn::agents::orchestrator_write_gate::{ChatWork, note_waiting_person};

fn s(text: &str) -> Value {
    Value::String(JsString::from(text))
}

fn obj(entries: Vec<(&str, Value)>) -> Object {
    let mut object = Object::new();
    for (key, value) in entries {
        object.insert(key, value);
    }
    object
}

async fn pause(ms: f64) {
    let done: Task<()> = Task::pending();
    let finish = done.clone();
    set_timeout(ms, move || finish.settle(()));
    done.await;
}

// ─── the sub-agent's provider, behind `Fetch` ────────────────────────────────

struct Once(RefCell<Option<Vec<u8>>>);

impl BodyStream for Once {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        let chunk: Task<Result<Option<Vec<u8>>, Thrown>> = Task::pending();
        chunk.settle(Ok(self.0.borrow_mut().take()));
        chunk
    }
    fn cancel(&self) -> Task<Result<(), Thrown>> {
        let done: Task<Result<(), Thrown>> = Task::pending();
        done.settle(Ok(()));
        done
    }
}

/// Plans, then deletes a note, then reports: the shape of a delegate's run.
#[derive(Default)]
struct SubAgent {
    deletes: Cell<u32>,
}

impl Fetch for SubAgent {
    fn fetch(&self, _: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let body = match &init.body {
            Some(FetchBody::Text(body)) => parse(body).unwrap(),
            Some(FetchBody::Bytes(body)) => parse(&String::from_utf8_lossy(body)).unwrap(),
            None => Value::Object(Object::new()),
        };
        // The original's stand-in has no streaming call: the sub-agent's stream fails (and is
        // logged, which the verifier reads), and the plain call answers.
        if body.get("stream") == Some(&Value::Bool(true)) {
            return reply(
                400.0,
                r#"{"error":{"message":"no streaming here"}}"#.to_owned(),
            );
        }
        let turns = body
            .get("messages")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .filter(|m| {
                m.get("role")
                    .and_then(Value::as_str)
                    .is_some_and(|r| r.to_string_lossy() == "assistant")
            })
            .count();
        let mut message = obj(vec![("role", s("assistant"))]);
        let mut finish = "stop";
        match turns {
            0 => {
                message.insert("content", s("Plan: delete the note."));
            }
            1 => {
                self.deletes.set(self.deletes.get() + 1);
                let function = obj(vec![
                    ("name", s("file_delete")),
                    ("arguments", s(r#"{"path":"note.txt"}"#)),
                ]);
                let call = obj(vec![
                    ("id", s(&format!("d{}", self.deletes.get()))),
                    ("type", s("function")),
                    ("function", Value::Object(function)),
                ]);
                message.insert("content", s(""));
                message.insert("tool_calls", Value::Array(vec![Value::Object(call)]));
                finish = "tool_calls";
            }
            _ => {
                message.insert("content", s("Done."));
            }
        }
        let choice = obj(vec![
            ("message", Value::Object(message)),
            ("finish_reason", s(finish)),
        ]);
        let usage = obj(vec![
            ("prompt_tokens", Value::Number(1.0)),
            ("completion_tokens", Value::Number(1.0)),
            ("total_tokens", Value::Number(2.0)),
        ]);
        let answer = stringify(&Value::Object(obj(vec![
            ("choices", Value::Array(vec![Value::Object(choice)])),
            ("usage", Value::Object(usage)),
        ])))
        .unwrap();
        reply(200.0, answer)
    }
}

fn reply(status: f64, body: String) -> Task<Result<Response, Thrown>> {
    let done: Task<Result<Response, Thrown>> = Task::pending();
    done.settle(Ok(Response::new(
        status,
        Headers::from_init(&[("content-type".to_owned(), "application/json".to_owned())]).unwrap(),
        Some(Rc::new(Once(RefCell::new(Some(body.into_bytes()))))),
    )));
    done
}

// ─── the parent's provider ───────────────────────────────────────────────────

/// Silent, except in the message case: there the parent's first turn makes two delegations in
/// background mode (as loop recovery does in an interactive run), inside whatever context
/// `handle_message` runs the turn in.
#[derive(Default)]
struct ParentModel {
    delegate_twice: RefCell<Option<Weak<Orchestrator>>>,
    results: RefCell<Vec<String>>,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for ParentModel {
    fn name(&self) -> String {
        "mock".to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 4096.0,
            tool_calling: true,
            system_prompt: true,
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
        let parent = self.delegate_twice.borrow_mut().take();
        if let Some(parent) = parent.and_then(|p| p.upgrade()) {
            for task in ["tidy the notes", "tidy the notes again"] {
                let result = execute(
                    parent.clone(),
                    "delegate_code_review",
                    obj(vec![("task", s(task))]),
                    None,
                )
                .await?;
                self.results.borrow_mut().push(result);
            }
        }
        Ok(ProviderResponse {
            text: JsString::from("**DONE** nothing left."),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: None,
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

struct Providers(Rc<ParentModel>);

impl PickedProviders for Providers {
    fn get_active_info(&self, _: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(Some(ActiveInfo {
            provider_name: Some("mock".to_owned()),
            model: Some("m".to_owned()),
            selection_mode: None,
        }))
    }
}

impl EngineProviderManager for Providers {}

impl RoutingProviders for Providers {
    fn get_provider(&self, _: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Ok(self.0.clone())
    }
    fn get_provider_by_name(
        &self,
        _: &str,
        _: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(Some(self.0.clone()))
    }
}

/// `executeToolCalls` of one call, in background mode.
async fn execute(
    parent: Rc<Orchestrator>,
    name: &str,
    input: Object,
    user_id: Option<String>,
) -> Result<String, AppError> {
    let call = ToolCall {
        id: s("tc"),
        name: name.to_owned(),
        input: Value::Object(input),
        provider_metadata: None,
    };
    let results = EngineShell(parent)
        .execute_tool_calls(
            "chat-1".to_owned(),
            vec![call],
            ToolExecutionOptions {
                mode: Some(ToolExecutionMode::Background),
                user_id,
                ..ToolExecutionOptions::default()
            },
        )
        .await?;
    Ok(results[0].content.to_string_lossy())
}

// ─── the channel and the deleting tool ───────────────────────────────────────

/// What the sender answers, and after how long.
#[derive(Default)]
struct Asked {
    answer: &'static str,
    after_ms: f64,
    requests: RefCell<Vec<(String, Option<String>)>>,
    open: Cell<u32>,
    most: Cell<u32>,
}

struct Telegram(Rc<Asked>);

#[async_trait::async_trait(?Send)]
impl IChannelSender for Telegram {
    async fn send_text(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        Ok(())
    }
    async fn send_markdown(
        &self,
        _: &str,
        _: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for Telegram {
    async fn request_confirmation(&self, req: ConfirmationRequest) -> Result<JsString, AppError> {
        let asked = &self.0;
        asked.requests.borrow_mut().push((req.chat_id, req.user_id));
        asked.open.set(asked.open.get() + 1);
        asked.most.set(asked.most.get().max(asked.open.get()));
        if asked.after_ms > 0.0 {
            // A late answer is waited for in virtual time, from the question on. Up to here the
            // write judge has run `git`, which the virtual clock cannot see: it would jump to
            // the end of the sub-agent's budget while git was still answering.
            sb_rt::use_virtual_time();
            pause(asked.after_ms).await;
        }
        asked.open.set(asked.open.get() - 1);
        Ok(JsString::from(asked.answer))
    }
}

impl Channel for Telegram {
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        Some(self)
    }
}

struct FileDelete(Rc<Cell<u32>>);

#[async_trait::async_trait(?Send)]
impl IToolBase for FileDelete {
    fn name(&self) -> String {
        "file_delete".to_owned()
    }
    fn description(&self) -> String {
        "delete a file".to_owned()
    }
    fn input_schema(&self) -> Object {
        obj(vec![
            ("type", s("object")),
            ("properties", Value::Object(Object::new())),
        ])
    }
    async fn execute(&self, _: Object, _: ToolContext) -> Result<ToolExecutionResult, AppError> {
        self.0.set(self.0.get() + 1);
        Ok(ToolExecutionResult {
            content: JsString::from("deleted"),
            is_error: None,
            metadata: None,
        })
    }
}

impl ITool for FileDelete {}

struct NoEvents;

impl Emit<LearningEvent> for NoEvents {
    fn emit(&self, _: &LearningEvent) {}
}

// ─── the setup ───────────────────────────────────────────────────────────────

struct Setup {
    parent: Rc<Orchestrator>,
    model: Rc<ParentModel>,
    asked: Rc<Asked>,
    deleted: Rc<Cell<u32>>,
    _dir: tempfile::TempDir,
}

fn setup(answer: &'static str, after_ms: f64, timeout_ms: f64) -> Setup {
    let dir = tempfile::TempDir::new().unwrap();
    let scratch = dir.path().to_string_lossy().into_owned();
    std::fs::write(
        dir.path().join("note.txt"),
        "a note nothing keeps a copy of\n",
    )
    .unwrap();

    let db = sb_sqlite::Db::spawn().unwrap();
    let storage = Rc::new(
        DaemonStorage::new(db.clone(), format!("{scratch}/daemon.db"))
            .with_strada_home(format!("{scratch}/home")),
    );
    storage.initialize().unwrap();
    let tracker = Rc::new(AgentBudgetTracker::new(storage.clone()));
    tracker.initialize().unwrap();
    let handle = storage.get_database().unwrap();
    let log = DelegationLog::new(db.clone(), handle.clone()).unwrap();

    let deleted: Rc<Cell<u32>> = Rc::default();
    let file_delete: Rc<dyn ITool> = Rc::new(FileDelete(deleted.clone()));
    let tiers: Vec<(ModelTier, String)> = [
        ModelTier::Local,
        ModelTier::Cheap,
        ModelTier::Standard,
        ModelTier::Premium,
    ]
    .into_iter()
    .map(|tier| (tier, "deepseek:m".to_owned()))
    .collect();
    let types = vec![DelegationTypeConfig {
        name: "code_review".to_owned(),
        tier: ModelTier::Cheap,
        timeout_ms,
        max_iterations: 6.0,
        system_prompt: None,
    }];
    let env = Env::default();
    let health = ProviderHealthRegistry::new(Default::default(), env.clone());
    let manager = DelegationManager::new(DelegationManagerOptions {
        authorized_paths_store: None,
        framework_prompt_generator: None,
        config: DelegationConfig {
            enabled: true,
            max_depth: 2.0,
            max_concurrent_per_parent: 3.0,
            tiers: tiers.clone(),
            types: types.clone(),
            verbosity: DelegationVerbosity::Quiet,
        },
        tier_router: Rc::new(TierRouter::new(&tiers, Some((db.clone(), handle))).unwrap()),
        delegation_log: log,
        event_bus: Rc::new(NoEvents),
        budget_tracker: tracker,
        project_path: scratch.clone(),
        read_only: false,
        default_language: None,
        stream_initial_timeout_ms: None,
        stream_stall_timeout_ms: None,
        streaming_enabled: None,
        strada_deps: StradaDepsStatus::default(),
        strada_config: None,
        parent_tools: vec![file_delete.clone()],
        tool_metadata_by_name: Rc::default(),
        shared_orchestrator_deps: Default::default(),
        api_keys: HashMap::from([("deepseek".to_owned(), ["test", "-key"].concat())]),
        // The original's sub-agent manager is mocked; the real one is given the key too.
        provider_credentials: Some(vec![(
            "deepseek".to_owned(),
            ProviderCredential {
                api_key: Some(["test", "-key"].concat()),
                ..ProviderCredential::default()
            },
        )]),
        provider_base_urls: None,
        provider_models: None,
        provider_response_timeout_ms: None,
        preferences_db_path: Some(format!("{scratch}/prefs")),
        verified_local_providers: Vec::new(),
        provider_chain: Vec::new(),
        chain_is_exhaustive: false,
        workspace_lease_manager: None,
        provider_router: None,
        vault_registry: None,
        vault_write_hook_budget_ms: None,
        rag_pipeline: None,
        model_intelligence: None,
        get_agent_budget_cap: None,
        env: env.clone(),
        provider_deps: ProviderDeps {
            http: Rc::new(SubAgent::default()),
            env,
            spawn_sync: ProviderDeps::default().spawn_sync,
        },
        provider_db: db.clone(),
        provider_health: health.clone(),
        create_orchestrator: orchestrator_factory(),
    });
    let agent = || DelegationParent::Id("agent-1".to_owned());
    let delegate: Rc<dyn ITool> = Rc::new(DelegationTool::new(
        types[0].clone(),
        manager.clone(),
        agent(),
        0.0,
    ));
    let swarm: Rc<dyn ITool> = Rc::new(SwarmTool::new(types, manager, agent(), 0.0, 3.0));

    let asked = Rc::new(Asked {
        answer,
        after_ms,
        ..Asked::default()
    });
    let model: Rc<ParentModel> = Rc::default();
    let mut options = OrchestratorOptions::new(
        Rc::new(Providers(model.clone())),
        vec![file_delete, delegate, swarm],
        Rc::new(Telegram(asked.clone())),
        scratch,
        health,
    );
    options.read_only = false;
    options.require_confirmation = true;
    options.streaming_enabled = Some(false);
    let chat_work: ChatWork = {
        let db = db.clone();
        Rc::new(move || {
            sb_records::tasks::chat_work_store::chat_work_store(&db)
                .map_err(|e| AppError::new(e.to_string()))
        })
    };
    options.chat_work = Some(chat_work.clone());
    let parent = Orchestrator::new(options).unwrap();
    note_waiting_person(&chat_work, "task_delegating", None, None, Some("sender-1")).unwrap();

    Setup {
        parent,
        model,
        asked,
        deleted,
        _dir: dir,
    }
}

impl Setup {
    /// A tool call of the task `task_delegating`.
    async fn run(&self, name: &'static str, input: Object) -> String {
        let parent = self.parent.clone();
        let context = TaskExecutionContext {
            chat_id: "chat-1".to_owned(),
            conversation_id: None,
            user_id: None,
            identity_key: None,
            task_run_id: Some("task_delegating".to_owned()),
            answering: None,
            delegated: None,
        };
        self.parent
            .clone()
            .with_task_execution_context(context, move || async move {
                execute(parent, name, input, Some("sender-1".to_owned()))
                    .await
                    .map_err(AgentError::from)
            })
            .await
            .map_err(AgentError::into_app_error)
            .unwrap()
    }

    /// A message answered on the spot: `handle_message` itself, whose turn delegates twice.
    async fn answer_delegating_twice(&self) {
        *self.model.delegate_twice.borrow_mut() = Some(Rc::downgrade(&self.parent));
        self.parent
            .handle_message(IncomingMessage {
                channel_type: ChannelType::Telegram,
                chat_id: "chat-1".to_owned(),
                conversation_id: None,
                monitor_scope: None,
                user_id: "sender-1".to_owned(),
                text: "tidy".to_owned().into(),
                attachments: None,
                reply_to: None,
                reply_token: None,
                timestamp: sb_rt::date_now(),
            })
            .await
            .unwrap();
    }

    fn asked_the_sender_once(&self, context: &str) {
        assert_eq!(
            *self.asked.requests.borrow(),
            [("chat-1".to_owned(), Some("sender-1".to_owned()))],
            "{context}"
        );
    }
}

fn case(test: impl AsyncFnOnce() + 'static) {
    run_case(true, test);
}

fn run_case(virtual_time: bool, test: impl AsyncFnOnce() + 'static) {
    static LOGGER: std::sync::Once = std::sync::Once::new();
    LOGGER.call_once(|| {
        let file =
            std::env::temp_dir().join(format!("chat-confirmation-{}.log", std::process::id()));
        sb_log::logger::create_logger("error", &file.to_string_lossy()).unwrap();
    });
    sb_rt::run(async move {
        if virtual_time {
            sb_rt::use_virtual_time();
        }
        test().await;
    })
    .unwrap();
}

// describe: a delegated sub-agent's writes

#[test]
fn are_asked_about_over_the_parent_s_chat_from_its_sender() {
    case(async || {
        let t = setup("Yes", 0.0, 60_000.0);
        let result = t
            .run(
                "delegate_code_review",
                obj(vec![("task", s("tidy the notes"))]),
            )
            .await;

        t.asked_the_sender_once(&result);
        assert_eq!(t.deleted.get(), 1);
    });
}

#[test]
fn go_one_question_at_a_time_across_a_swarm_and_a_no_ends_the_asking() {
    case(async || {
        let t = setup("No", 50.0, 60_000.0);
        let task =
            |name: &str| Value::Object(obj(vec![("task", s(name)), ("type", s("code_review"))]));
        let result = t
            .run(
                "swarm_tasks",
                obj(vec![("tasks", Value::Array(vec![task("a"), task("b")]))]),
            )
            .await;

        assert_eq!(t.asked.most.get(), 1, "{result}");
        assert_eq!(t.asked.requests.borrow().len(), 1, "{result}");
        assert_eq!(t.deleted.get(), 0);
    });
}

#[test]
fn are_asked_about_when_a_run_answering_a_message_delegates_and_its_no_holds() {
    case(async || {
        let t = setup("No", 0.0, 60_000.0);
        t.answer_delegating_twice().await;

        assert_eq!(t.model.results.borrow().len(), 2);
        t.asked_the_sender_once(&t.model.results.borrow().join("\n"));
        assert_eq!(t.deleted.get(), 0);
    });
}

// The channel's own limit bounds a question, not what is left of the sub-agent's time.
#[test]
fn wait_for_the_sender_past_the_sub_agent_s_time_budget_and_run_on_a_late_yes() {
    // Starts on the real clock; the question turns it virtual (see `request_confirmation`).
    run_case(false, async || {
        let t = setup("Yes", 6_000.0, 5_000.0);
        let result = t
            .run(
                "delegate_code_review",
                obj(vec![("task", s("tidy the notes"))]),
            )
            .await;

        assert_eq!(t.asked.requests.borrow().len(), 1, "{result}");
        assert_eq!(t.deleted.get(), 1, "{result}");
        assert!(!result.contains("Sub-agent failed"), "{result}");
    });
}
