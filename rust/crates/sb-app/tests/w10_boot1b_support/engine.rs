//! The collaborators of the engine's accounting and review, as the model selection tests build
//! them.

#![allow(dead_code, clippy::unwrap_used)]

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_engine::agent_core::engine::accounting::{AccountingDeps, MetricsRecording, PhaseRecorder};
use sb_engine::agent_core::engine::engine_deps::RoutingContextSource;
use sb_engine::agent_core::engine::review::{EngineClassifier, ReviewDeps};
use sb_engine::agent_core::engine::synthesis::{EngineProviderManager, SynthesisDeps};
use sb_js::JsString;
use sb_kernel::agent_core::routing::provider_router::ProviderRouter;
use sb_kernel::agent_core::routing::task_classifier::TaskClassifier;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_turn::agents::orchestrator_supervisor_routing::accounting::{
    UsageMetrics, UsageRateLimiter,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::{
    SupervisorAssignment, SupervisorRole, SupervisorRoutingContext, TaskClassifying,
};

pub fn classification(kind: TaskType) -> TaskClassification {
    TaskClassification {
        r#type: kind,
        complexity: TaskComplexity::Moderate,
        criticality: TaskCriticality::Medium,
    }
}

struct Named(String);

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
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        Err(AppError::new("not asked"))
    }
}

/// An executor's assignment to `seat` and `model`.
pub fn assignment(seat: &str, model: &str) -> SupervisorAssignment {
    SupervisorAssignment {
        role: SupervisorRole::Executor,
        provider_name: seat.to_owned(),
        model_id: Some(model.to_owned()),
        provider: Rc::new(Named(seat.to_owned())),
        reason: "r".to_owned(),
        trace_source: None,
        assignment_version: None,
        catalog_version: None,
        served_by: None,
        substitution: None,
    }
}

/// `None` is the real `TaskClassifier`.
struct Classifier(Option<TaskType>);

impl TaskClassifying for Classifier {
    fn classify(&self, prompt: &str) -> TaskClassification {
        let mut task = TaskClassifier::new().classify(prompt);
        if let Some(kind) = self.0 {
            task.r#type = kind;
        }
        task
    }
}

impl EngineClassifier for Classifier {
    /// A named kind is the original's `{ type, complexity: "simple", criticality: "low" }`.
    fn classify(&self, prompt: &str) -> TaskClassification {
        match self.0 {
            Some(kind) => TaskClassification {
                r#type: kind,
                complexity: TaskComplexity::Simple,
                criticality: TaskCriticality::Low,
            },
            None => TaskClassifier::new().classify(prompt),
        }
    }
    fn classify_tool_call(&self, tool_name: &str) -> TaskClassification {
        EngineClassifier::classify_tool_call(&TaskClassifier::new(), tool_name)
    }
}

/// A classifier that says every prompt is of `kind`, else the real one.
pub fn classifier(kind: Option<TaskType>) -> Rc<dyn TaskClassifying> {
    Rc::new(Classifier(kind))
}

pub struct Deps {
    router: Rc<ProviderRouter>,
    run: String,
    providers: Option<Rc<dyn EngineProviderManager>>,
    classifier: Option<TaskType>,
}

impl Deps {
    /// `run` is the task run id of a call that names none.
    pub fn new(router: Rc<ProviderRouter>, run: &str) -> Self {
        Self {
            router,
            run: run.to_owned(),
            providers: None,
            classifier: None,
        }
    }

    pub fn providers(mut self, providers: Rc<dyn EngineProviderManager>) -> Self {
        self.providers = Some(providers);
        self
    }

    pub fn classifying(mut self, kind: TaskType) -> Self {
        self.classifier = Some(kind);
        self
    }
}

impl RoutingContextSource for Deps {
    fn get_supervisor_routing_context(&self) -> SupervisorRoutingContext {
        SupervisorRoutingContext {
            provider_manager: self.providers.clone().unwrap(),
            provider_router: None,
            model_intelligence: None,
            metrics: None,
            rate_limiter: None,
            task_classifier: Rc::new(Classifier(self.classifier)),
            health: ProviderHealthRegistry::new(Default::default(), Default::default()),
        }
    }
}

impl AccountingDeps for Deps {
    fn resolve_task_run_id(&self, _: Option<&str>, explicit: Option<&str>) -> Option<String> {
        Some(explicit.unwrap_or(&self.run).to_owned())
    }
    fn provider_router(&self) -> Option<Rc<dyn PhaseRecorder>> {
        Some(self.router.clone())
    }
    fn metrics_recorder(&self) -> Option<Rc<dyn MetricsRecording>> {
        None
    }
    fn metrics(&self) -> Option<Rc<dyn UsageMetrics>> {
        None
    }
    fn rate_limiter(&self) -> Option<Rc<dyn UsageRateLimiter>> {
        None
    }
}

impl SynthesisDeps for Deps {
    fn provider_manager(&self) -> Rc<dyn EngineProviderManager> {
        self.providers.clone().unwrap()
    }
}

impl ReviewDeps for Deps {
    fn system_prompt(&self) -> JsString {
        "SYSTEM".into()
    }
    fn task_classifier(&self) -> Rc<dyn EngineClassifier> {
        Rc::new(Classifier(self.classifier))
    }
    fn streaming_enabled(&self) -> Option<bool> {
        Some(false)
    }
}
