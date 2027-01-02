//! The real admission over a scripted provider manager and a silent channel, and the providers
//! the real brain, decomposer and matcher call.
#![allow(dead_code)]

use std::cell::Cell;
use std::rc::Rc;

use async_trait::async_trait;
use sb_agent::agents::orchestrator::{OrchestratorChannel, OrchestratorOptions};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::config::subsystem_config_types::{
    ComplexityThreshold, SupervisorConfig, VerificationMode,
};
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_goals::goals::decompose::decomposer::{DecomposerSettings, GoalDecomposer};
use sb_js::JsString;
use sb_log::runtime_paths::Env;
use sb_orchestrate::supervisor::capability_matcher::CapabilityMatcher;
use sb_orchestrate::supervisor::provider_assigner::{
    ProviderAssigner, ProviderDescriptor, registry_liveness,
};
use sb_orchestrate::supervisor::supervisor_brain::{SupervisorBrain, SupervisorBrainOptions};
use sb_providers::agents::providers::selection::model_selector::{ActiveInfo, PickedProviders};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::RoutingProviders;

use super::verifier::{health, response};

/// A provider that always answers `text` with `usage`, counting its calls.
pub struct Fixed {
    pub name: String,
    pub vision: bool,
    pub text: &'static str,
    pub usage: (f64, f64),
    pub calls: Cell<usize>,
}

impl Fixed {
    pub fn new(name: &str, vision: bool, text: &'static str, usage: (f64, f64)) -> Rc<Self> {
        Rc::new(Self {
            name: name.to_string(),
            vision,
            text,
            usage,
            calls: Cell::new(0),
        })
    }
}

#[async_trait(?Send)]
impl IAIProvider for Fixed {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 8192.0,
            streaming: false,
            tool_calling: self.vision,
            vision: self.vision,
            system_prompt: true,
            ..ProviderCapabilities::default()
        }
    }

    async fn chat(
        &self,
        _system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.calls.set(self.calls.get() + 1);
        Ok(response(self.text, Some(self.usage)))
    }
}

pub struct Providers {
    pub provider: Rc<dyn IAIProvider>,
    pub active: &'static str,
}

impl PickedProviders for Providers {
    fn get_active_info(&self, _: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(Some(ActiveInfo {
            provider_name: Some(self.active.to_string()),
            model: Some("default".to_string()),
            selection_mode: None,
        }))
    }
}

impl EngineProviderManager for Providers {}

impl RoutingProviders for Providers {
    fn get_provider(&self, _: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Ok(self.provider.clone())
    }

    fn get_provider_by_name(
        &self,
        _: &str,
        _: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(Some(self.provider.clone()))
    }
}

struct Cli;

#[async_trait(?Send)]
impl IChannelSender for Cli {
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

impl Channel for Cli {}

pub fn admission_options(providers: Providers) -> OrchestratorOptions {
    let channel: Rc<dyn OrchestratorChannel> = Rc::new(Cli);
    let mut options = OrchestratorOptions::new(
        Rc::new(providers),
        Vec::new(),
        channel,
        "/invented/test-project".to_string(),
        health(),
    );
    options.read_only = false;
    options.require_confirmation = false;
    options.env = Some(std::rc::Rc::new(sb_log::runtime_paths::Env::from(
        sb_replay::tool_failure_env(),
    )));
    options
}

/// `new GoalDecomposer(planner, 1, [0])`.
pub fn decomposer(planner: Rc<dyn IAIProvider>) -> Rc<GoalDecomposer> {
    GoalDecomposer::new(
        Some(planner),
        health(),
        Rc::new(Env::default()),
        DecomposerSettings {
            max_depth: 1.0,
            outage_backoff_ms: vec![0.0],
            streaming_enabled: None,
        },
    )
}

/// The real brain with one provider to assign, verification off.
pub fn brain(
    decomposer: Rc<GoalDecomposer>,
    max_parallel_nodes: f64,
    triage: Option<Rc<dyn IAIProvider>>,
) -> SupervisorBrain {
    use sb_goals::supervisor::supervisor_types::CapabilityTag as Tag;
    SupervisorBrain::new(SupervisorBrainOptions {
        config: SupervisorConfig {
            enabled: true,
            complexity_threshold: ComplexityThreshold::Complex,
            max_parallel_nodes,
            node_timeout_ms: 5000.0,
            verification_mode: VerificationMode::Disabled,
            verification_budget_pct: 15.0,
            triage_provider: "groq".to_string(),
            max_failure_budget: 3.0,
            diversity_cap: 0.6,
        },
        decomposer,
        capability_matcher: Rc::new(CapabilityMatcher::new(triage)),
        provider_assigner: Rc::new(ProviderAssigner::new(
            vec![ProviderDescriptor {
                name: "worker".to_string(),
                model: "w".to_string(),
                scores: vec![
                    (Tag::Reasoning, 0.9),
                    (Tag::Vision, 0.9),
                    (Tag::CodeGen, 0.9),
                    (Tag::ToolUse, 0.9),
                    (Tag::LongContext, 0.9),
                    (Tag::Speed, 0.5),
                    (Tag::Cost, 0.4),
                    (Tag::Quality, 0.9),
                    (Tag::Creative, 0.8),
                ],
            }],
            registry_liveness(None),
            None,
        )),
        event_emitter: None,
        verify_node: None,
        goal_storage: None,
    })
}
