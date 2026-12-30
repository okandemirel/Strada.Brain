//! What the W7-ENG2 tests share: fixture readers, silent collaborators and a run context.
#![allow(dead_code, clippy::unwrap_used)]

pub mod deps;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_engine::agent_core::engine::engine_deps::{EngineRunContext, ToolExecutionMode};
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_kernel::agent_core::control::iteration_health_core_adapter::IterationHealthCoreAdapter;
use sb_kernel::agents::iteration_health_tracker::IterationHealthTracker;
use sb_session::agents::orchestrator_session_manager::{
    InteractionPolicy, Session, SessionManager, SessionManagerDeps, SessionRef,
};
use sb_session::agents::recall_ledger::RecallLedger;
use sb_verify::agents::autonomy::error_recovery::ErrorRecoveryEngine;
use sb_verify::agents::autonomy::execution_journal::ExecutionJournal;
use sb_verify::agents::autonomy::interaction_policy::InteractionGateState;
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use sb_verify::agents::autonomy::strada_conformance::{
    ConformanceGuardOptions, StradaConformanceGuard,
};
use sb_verify::agents::autonomy::task_planner::{TaskPlanner, TaskPlannerOptions};

/// A member that is there: the fixture writes `undefined` as a `$js` object.
pub fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key).filter(|v| {
        v.get("$js")
            .and_then(Value::as_str)
            .is_none_or(|k| *k != "undefined")
    })
}

/// A member that is there and not `null`.
pub fn some<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    get(v, key).filter(|v| !matches!(v, Value::Null))
}

pub fn text(v: &Value, key: &str) -> Option<String> {
    get(v, key)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
}

pub fn js_text(v: &Value, key: &str) -> Option<JsString> {
    get(v, key).and_then(Value::as_str).cloned()
}

pub fn number(v: &Value, key: &str) -> Option<f64> {
    get(v, key).and_then(Value::as_number)
}

pub fn flag(v: &Value, key: &str) -> bool {
    get(v, key).and_then(Value::as_bool).unwrap_or(false)
}

pub fn items<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    get(v, key).and_then(Value::as_array).unwrap_or_default()
}

pub fn strings(v: &Value, key: &str) -> Vec<String> {
    items(v, key)
        .iter()
        .filter_map(|s| match s {
            Value::String(s) => Some(s.to_string_lossy()),
            _ => None,
        })
        .collect()
}

/// `JSON.stringify` writes a non-finite number as `null`; the recorders write its name.
pub fn num(n: f64) -> Value {
    if n.is_finite() {
        Value::Number(n)
    } else if n.is_nan() {
        "NaN".into()
    } else if n > 0.0 {
        "Infinity".into()
    } else {
        "-Infinity".into()
    }
}

pub fn opt<T: Into<Value>>(v: Option<T>) -> Value {
    v.map_or(Value::Null, Into::into)
}

pub fn array(values: Vec<Value>) -> Value {
    Value::Array(values)
}

/// An object of the members that are there.
pub fn object(members: Vec<(&str, Option<Value>)>) -> Value {
    Value::Object(
        members
            .into_iter()
            .filter_map(|(k, v)| v.map(|v| (k, v)))
            .collect::<Object>(),
    )
}

/// A provider that is only named.
pub struct Named(pub String);

#[async_trait::async_trait(?Send)]
impl IAIProvider for Named {
    fn name(&self) -> String {
        self.0.clone()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }
    async fn chat(
        &self,
        _system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        Err(AppError::new("not called"))
    }
}

pub fn provider(name: &str) -> Rc<dyn IAIProvider> {
    Rc::new(Named(name.to_owned()))
}

/// What a channel was asked to send, as the recorders note it.
#[derive(Default)]
pub struct Channel {
    pub sent: RefCell<Vec<Value>>,
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Channel {
    async fn send_text(&self, chat_id: &str, body: &JsString) -> Result<(), AppError> {
        self.sent.borrow_mut().push(array(vec![
            "text".into(),
            chat_id.into(),
            Value::String(body.clone()),
        ]));
        Ok(())
    }

    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        let options = options.map_or(Value::Null, |o| {
            let attribution = o.response_attribution.map(|a| {
                object(vec![
                    (
                        "instinctIds",
                        Some(array(
                            a.instinct_ids.iter().map(|i| i.as_str().into()).collect(),
                        )),
                    ),
                    ("warnedRules", Some(array(Vec::new()))),
                    ("runId", a.run_id.map(Value::from)),
                ])
            });
            object(vec![("responseAttribution", attribution)])
        });
        self.sent.borrow_mut().push(array(vec![
            "markdown".into(),
            chat_id.into(),
            Value::String(markdown.clone()),
            options,
        ]));
        Ok(())
    }
}

#[derive(Default)]
pub struct Policy;

impl InteractionPolicy for Policy {
    fn get(&self, _chat_id: &str) -> Option<InteractionGateState> {
        None
    }
}

pub fn session_manager(channel: Rc<Channel>) -> Rc<SessionManager> {
    SessionManager::new(SessionManagerDeps {
        channel,
        interaction_policy: Rc::new(Policy),
        active_goal_trees: Rc::default(),
        pending_resume_trees: Rc::default(),
        memory_manager: None,
        session_summarizer: None,
        re_retrieval_config: None,
        embedding_provider: None,
        rag_pipeline: None,
        instinct_retriever: None,
        event_emitter: None,
        task_execution_store: None,
        sessions_dir: None,
    })
    .unwrap()
}

pub fn session() -> SessionRef {
    Rc::new(RefCell::new(Session::default()))
}

/// A run context with nothing in it; a test sets the fields it needs.
pub fn run_context() -> EngineRunContext {
    let tracker = Rc::new(IterationHealthTracker::new());
    EngineRunContext {
        on_usage: None,
        iteration_health: tracker.clone(),
        health_adapter: Rc::new(IterationHealthCoreAdapter::new(tracker, "")),
        session: session(),
        request_text: JsString::new(),
        chat_id: "chat-1".to_owned(),
        metric_id: None,
        tool_exec_mode: ToolExecutionMode::Interactive,
        workspace_lease: None,
        workspace_lease_retained: None,
        goal_context: None,
        real_tree_run: false,
        execution_journal: Rc::new(RefCell::new(ExecutionJournal::new(&JsString::new()))),
        self_verification: Rc::new(RefCell::new(SelfVerification::new())),
        strada_conformance: Rc::new(StradaConformanceGuard::new(
            None,
            ConformanceGuardOptions::default(),
        )),
        error_recovery: Rc::new(ErrorRecoveryEngine::new()),
        task_planner: Rc::new(RefCell::new(
            TaskPlanner::new(TaskPlannerOptions::default()),
        )),
        control_loop_tracker: None,
        system_prompt: RefCell::new(JsString::new()),
        goals_decomposed: Cell::new(false),
        restrict_to_progress_tools: Cell::new(false),
        identity_key: "user-1".to_owned(),
        user_id: None,
        memory_owner_id: None,
        channel_type: None,
        attachments: None,
        conversation_scope: None,
        project_world_fingerprint: None,
        execution_strategy: RefCell::new(None),
        last_assignment: RefCell::new(None),
        last_tool_names: RefCell::new(Vec::new()),
        last_provider_capabilities: RefCell::new(None),
        cumulative_output_tokens: Cell::new(0.0),
        task_started_at_ms: 0.0,
        progress_language: ProgressLanguage::En,
        progress_title: JsString::new(),
        emit_progress: Rc::new(|_| Ok(())),
        worker_collector: None,
        profile_language: None,
        joins_parent_episode: false,
        worker_monitor_scope: None,
        memory_refresher: None,
        recall_ledger: RefCell::new(RecallLedger::default()),
        fixed_execution_strategy: None,
        plain_loop_step_index: Cell::new(0.0),
    }
}
