//! A provider manager and scripted reviewers for the node verifier.
#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use async_trait::async_trait;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, StreamCallback,
    TokenUsage, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions,
};
use sb_contracts::supervisor::supervisor_types::{
    FileChange, FileChangeAction, NodeResult, NodeStatus, SupervisorContext,
};
use sb_js::JsString;
use sb_orchestrate::supervisor::supervisor_verification::{
    Candidate, NodeVerifier, VerifierProviders, create_supervisor_node_verifier,
};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::selection::model_selector::{
    AvailableProvider, PickedProviders,
};

/// One scripted reply: the chunks a streamed call emits, and what the call settles with.
pub struct Reply {
    pub chunks: Vec<&'static str>,
    pub result: Result<ProviderResponse, AppError>,
}

pub fn response(text: &str, usage: Option<(f64, f64)>) -> ProviderResponse {
    ProviderResponse {
        text: JsString::from(text),
        tool_calls: Vec::new(),
        stop_reason: StopReason::EndTurn,
        usage: usage.map(|(input, output)| TokenUsage {
            input_tokens: input,
            output_tokens: output,
            total_tokens: input + output,
            ..TokenUsage::default()
        }),
        served_by: None,
        meta: None,
        auxiliary_usage: None,
    }
}

pub fn says(text: &'static str) -> Reply {
    Reply {
        chunks: vec![text],
        result: Ok(response(text, None)),
    }
}

pub struct Reviewer {
    name: String,
    streaming: bool,
    /// Advertises streaming and has only `chat`.
    chat_only: Cell<bool>,
    reply: Reply,
    pub chats: Cell<usize>,
    pub streams: Cell<usize>,
    pub prompts: RefCell<Vec<JsString>>,
}

impl Reviewer {
    pub fn new(name: &str, streaming: bool, reply: Reply) -> Rc<Self> {
        Rc::new(Self {
            name: name.to_string(),
            streaming,
            chat_only: Cell::new(false),
            reply,
            chats: Cell::new(0),
            streams: Cell::new(0),
            prompts: RefCell::default(),
        })
    }

    pub fn without_chat_stream(self: Rc<Self>) -> Rc<Self> {
        self.chat_only.set(true);
        self
    }
}

#[async_trait(?Send)]
impl IAIProvider for Reviewer {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 4096.0,
            streaming: self.streaming,
            tool_calling: true,
            system_prompt: true,
            ..ProviderCapabilities::default()
        }
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.chats.set(self.chats.get() + 1);
        self.prompts.borrow_mut().push(system_prompt.clone());
        self.reply.result.clone()
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        let provider: Rc<dyn IStreamingProvider> = self.clone();
        (self.streaming && !self.chat_only.get()).then_some(provider)
    }
}

#[async_trait(?Send)]
impl IStreamingProvider for Reviewer {
    async fn chat_stream(
        &self,
        system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        on_chunk: StreamCallback,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.streams.set(self.streams.get() + 1);
        self.prompts.borrow_mut().push(system_prompt.clone());
        for chunk in &self.reply.chunks {
            on_chunk(JsString::from(*chunk));
        }
        self.reply.result.clone()
    }
}

#[derive(Default)]
pub struct Manager {
    /// `None`: the manager has no `listExecutionCandidates`.
    pub candidates: Option<Vec<(&'static str, &'static str)>>,
    pub available: Vec<(&'static str, &'static str)>,
    /// The one provider it can build, under this name.
    pub builds: Option<(&'static str, Rc<Reviewer>)>,
    /// Builds its provider whatever the name asked.
    pub any_name: bool,
}

impl PickedProviders for Manager {
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(self
            .available
            .iter()
            .map(|(name, model)| AvailableProvider {
                name: (*name).to_string(),
                default_model: Some((*model).to_string()),
            })
            .collect())
    }
}

impl VerifierProviders for Manager {
    fn list_execution_candidates(
        &self,
        _identity_key: Option<&str>,
    ) -> Option<Result<Vec<Candidate>, AppError>> {
        self.candidates.as_ref().map(|all| {
            Ok(all
                .iter()
                .map(|(name, model)| ((*name).to_string(), Some((*model).to_string())))
                .collect())
        })
    }

    fn get_provider_by_name(
        &self,
        name: &str,
        _model: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(self.builds.as_ref().and_then(|(known, provider)| {
            (self.any_name || *known == name).then(|| provider.clone() as Rc<dyn IAIProvider>)
        }))
    }

    fn get_primary_provider_by_name(
        &self,
        _name: &str,
        _model: Option<&str>,
    ) -> Option<Result<Option<Rc<dyn IAIProvider>>, AppError>> {
        None
    }

    fn allows_provider(&self, _name: &str) -> Option<bool> {
        None
    }
}

pub fn health() -> ProviderHealthRegistry {
    ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default())
}

pub fn verifier(manager: Manager, streaming_enabled: Option<bool>) -> NodeVerifier {
    create_supervisor_node_verifier(Rc::new(manager), health(), streaming_enabled)
}

/// A node `claude` worked on.
pub fn worker_node() -> NodeResult {
    NodeResult {
        node_id: "node-1".to_string(),
        status: NodeStatus::Ok,
        output: JsString::from("Implemented the endpoint."),
        blocked_reason: None,
        artifacts: vec![FileChange {
            path: "src/api/auth.ts".to_string(),
            action: FileChangeAction::Modify,
        }],
        tool_results: Vec::new(),
        provider: "claude".to_string(),
        model: "worker-model".to_string(),
        cost: 0.1,
        duration: 100.0,
        terminal_key: None,
        infrastructure_fault: None,
    }
}

pub fn chat_context() -> SupervisorContext {
    let mut context = SupervisorContext::default();
    context.envelope.chat_id = "chat-1".to_string();
    context
}
