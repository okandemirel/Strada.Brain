//! Boot stage: the Supervisor Brain.

use std::rc::Rc;

use sb_config::config::config_types::Config;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::providers::provider_types::ProviderExecutionCandidate;
use sb_goals::goals::decompose::decomposer::GoalDecomposer;
use sb_goals::goals::decompose::prompt::{DecompositionContext, FallibleSection, Section};
use sb_goals::supervisor::supervisor_types::CapabilityTag;
use sb_js::JsString;
use sb_js::json::Value;
use sb_js::number::to_fixed;
use sb_log::Meta;
use sb_log::logger::Logger;
use sb_orchestrate::supervisor::capability_matcher::CapabilityMatcher;
use sb_orchestrate::supervisor::node_model_choice::supervisor_node_choice;
use sb_orchestrate::supervisor::provider_assigner::{
    ProviderAssigner, ProviderDescriptor, registry_liveness,
};
use sb_orchestrate::supervisor::supervisor_brain::pipeline::{
    SupervisorBrain, SupervisorBrainOptions,
};
use sb_orchestrate::supervisor::supervisor_brain::{NodeStatusStore, SupervisorDecomposer};
use sb_orchestrate::supervisor::supervisor_verification::{
    VerifierProviders, create_supervisor_node_verifier,
};
use sb_providers::agents::providers::provider_behavioral_profiles::{
    BehavioralDimension as D, get_baseline_profile, static_baseline_profiles,
};
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_manager::ProviderManager;

#[derive(Default)]
pub struct SupervisorStageResult {
    pub supervisor_brain: Option<Rc<SupervisorBrain>>,
}

/// What the stage asks of the provider manager.
pub trait SupervisorProviders: VerifierProviders {
    /// `listRoutable()`.
    fn routable(&self) -> Vec<ProviderExecutionCandidate>;
    /// `getProviderCapabilities(name, model)`.
    fn capabilities(&self, name: &str, model: Option<&str>) -> Option<ProviderCapabilities>;
    /// `getProviderByName(name)`.
    fn by_name(&self, name: &str) -> Option<Rc<dyn IAIProvider>>;
    /// `allowsProvider(name)`.
    fn allows(&self, name: &str) -> bool;
    /// `getProvider("")`.
    fn on_chain(&self) -> Result<Rc<dyn IAIProvider>, AppError>;
}

impl SupervisorProviders for ProviderManager {
    fn routable(&self) -> Vec<ProviderExecutionCandidate> {
        self.list_routable()
    }
    fn capabilities(&self, name: &str, model: Option<&str>) -> Option<ProviderCapabilities> {
        self.get_provider_capabilities(name, model)
    }
    fn by_name(&self, name: &str) -> Option<Rc<dyn IAIProvider>> {
        ProviderManager::get_provider_by_name(self, name, None)
    }
    fn allows(&self, name: &str) -> bool {
        self.allows_provider(name)
    }
    fn on_chain(&self) -> Result<Rc<dyn IAIProvider>, AppError> {
        ProviderManager::get_provider(self, "")
    }
}

/// The decomposer as the stage takes it.
pub trait StageDecomposer: SupervisorDecomposer {
    fn set_context(&self, context: DecompositionContext);
}

impl StageDecomposer for GoalDecomposer {
    fn set_context(&self, context: DecompositionContext) {
        self.set_decomposition_context(context);
    }
}

type CreateMatcher =
    Box<dyn Fn(Option<Rc<dyn IAIProvider>>) -> Result<Rc<CapabilityMatcher>, AppError>>;
type BuildDescriptors = Box<dyn Fn(&dyn SupervisorProviders) -> Vec<ProviderDescriptor>>;

/// What a test replaces.
#[allow(clippy::type_complexity)]
#[derive(Default)]
pub struct SupervisorStageDeps {
    pub create_capability_matcher: Option<CreateMatcher>,
    pub create_supervisor_brain: Option<Box<dyn Fn(SupervisorBrainOptions) -> Rc<SupervisorBrain>>>,
    pub build_provider_descriptors: Option<BuildDescriptors>,
}

const BASELINE_SCORES: [(CapabilityTag, f64); 9] = [
    (CapabilityTag::Reasoning, 0.5),
    (CapabilityTag::Vision, 0.0),
    (CapabilityTag::CodeGen, 0.5),
    (CapabilityTag::ToolUse, 0.5),
    (CapabilityTag::LongContext, 0.5),
    (CapabilityTag::Speed, 0.5),
    (CapabilityTag::Cost, 0.5),
    (CapabilityTag::Quality, 0.5),
    (CapabilityTag::Creative, 0.5),
];

fn set(scores: &mut [(CapabilityTag, f64)], tag: CapabilityTag, value: impl Fn(f64) -> f64) {
    for (have, score) in scores {
        if *have == tag {
            *score = value(*score);
        }
    }
}

/// Supervisor descriptors of the providers that may route, scored from what they can do and
/// what they are good at.
pub fn build_provider_descriptors(providers: &dyn SupervisorProviders) -> Vec<ProviderDescriptor> {
    let profiles = static_baseline_profiles();
    providers
        .routable()
        .into_iter()
        .map(|entry| {
            let capabilities =
                providers.capabilities(&entry.name, Some(entry.default_model.as_str()));
            let mut scores = BASELINE_SCORES.to_vec();
            if let Some(can) = capabilities {
                if can.vision {
                    set(&mut scores, CapabilityTag::Vision, |_| 0.9);
                }
                if can.tool_calling {
                    set(&mut scores, CapabilityTag::ToolUse, |_| 0.8);
                }
                if can.thinking_supported == Some(true) {
                    set(&mut scores, CapabilityTag::Reasoning, |_| 0.85);
                    set(&mut scores, CapabilityTag::Quality, |_| 0.8);
                }
                if can.context_window.is_some_and(|w| w >= 128_000.0) {
                    set(&mut scores, CapabilityTag::LongContext, |_| 0.9);
                } else if can.context_window.is_some_and(|w| w >= 32_000.0) {
                    set(&mut scores, CapabilityTag::LongContext, |_| 0.7);
                }
                if can.tool_calling {
                    set(&mut scores, CapabilityTag::CodeGen, |_| 0.7);
                }
            }

            let key = sb_js::to_lower_case(&entry.name);
            if let Some(profile) = profiles.iter().find(|p| p.provider_id == *key.as_str()) {
                let mut lift = |tag, value: f64| {
                    set(&mut scores, tag, |have| sb_js::number::js_max(have, value));
                };
                let d = |dimension| profile.score(dimension);
                lift(
                    CapabilityTag::Reasoning,
                    (d(D::ComplexReasoning) + d(D::DeepPlanning)) / 2.0,
                );
                lift(
                    CapabilityTag::CodeGen,
                    (d(D::CodeRefactoring) + d(D::FastExecution)) / 2.0,
                );
                lift(CapabilityTag::ToolUse, d(D::ToolCallReliability));
                lift(CapabilityTag::Speed, d(D::FastExecution));
                lift(CapabilityTag::Cost, d(D::CostEfficiency));
                lift(CapabilityTag::LongContext, d(D::ContextManagement));
                lift(
                    CapabilityTag::Quality,
                    (d(D::DeepPlanning) + d(D::ErrorRecovery)) / 2.0,
                );
                lift(CapabilityTag::Creative, d(D::IntentUnderstanding));
            }

            ProviderDescriptor {
                name: entry.name,
                model: entry.default_model,
                scores,
            }
        })
        .collect()
}

/// The strengths and weaknesses of the primary provider, from its baseline profile.
fn provider_strengths_summary(provider_name: Option<&str>) -> Option<String> {
    let name = provider_name.filter(|name| !name.is_empty())?;
    let profile = get_baseline_profile(name)?;
    let mut sorted: Vec<_> = profile.scores().collect();
    sorted.sort_by(|(_, a), (_, b)| b.total_cmp(a));
    let format = |(dimension, score): &(D, f64)| {
        format!(
            "{} ({})",
            dimension.as_str(),
            to_fixed(*score, 2).unwrap_or_default()
        )
    };
    let top: Vec<String> = sorted.iter().take(3).map(format).collect();
    let bottom: Vec<String> = sorted.iter().rev().take(3).map(format).collect();
    Some(format!(
        "Primary provider: {name}. Strengths: {}. Weaknesses: {}.",
        top.join(", "),
        bottom.join(", ")
    ))
}

#[allow(clippy::type_complexity)]
pub struct SupervisorStageParams {
    pub config: Rc<Config>,
    pub logger: &'static Logger,
    pub provider_manager: Rc<dyn SupervisorProviders>,
    pub goal_decomposer: Option<Rc<dyn StageDecomposer>>,
    /// Node-status sink of the resume re-verification.
    pub goal_storage: Option<Rc<dyn NodeStatusStore>>,
    /// The framework API. A getter: its generator is wired after this runs.
    pub get_framework_knowledge: Option<FallibleSection>,
    /// What the project already holds, measured when a plan is written.
    pub get_project_inventory: Option<Section>,
    /// Told when the supervisor was enabled but could not be built.
    pub on_degraded: Option<Rc<dyn Fn(&str)>>,
    pub health: ProviderHealthRegistry,
}

fn meta<const N: usize>(pairs: [(&str, Value); N]) -> Option<Meta> {
    Some(pairs.into_iter().collect())
}

fn describe_loss(cause: &str) -> String {
    format!(
        "Supervisor Brain unavailable: {cause}. Complex tasks and campaign milestones run as a single direct worker this session — no goal DAG, no wave dispatch, no cross-provider node verification."
    )
}

pub fn initialize_supervisor_stage(
    params: SupervisorStageParams,
    deps: &SupervisorStageDeps,
) -> SupervisorStageResult {
    let logger = params.logger;
    if !params.config.supervisor.enabled {
        let _ = logger.debug("Supervisor Brain disabled by configuration", None);
        return SupervisorStageResult::default();
    }

    let Some(decomposer) = params.goal_decomposer.clone() else {
        let _ = logger.warn(
            "Supervisor Brain requires GoalDecomposer but none available; skipping",
            None,
        );
        if let Some(degraded) = &params.on_degraded {
            degraded(&describe_loss(
                "the GoalDecomposer did not initialize (see the goal-context stage warning)",
            ));
        }
        return SupervisorStageResult::default();
    };

    let on_degraded = params.on_degraded.clone();
    match build_supervisor(params, deps, decomposer) {
        Ok(brain) => SupervisorStageResult {
            supervisor_brain: Some(brain),
        },
        Err(error) => {
            let _ = logger.warn(
                "Supervisor Brain initialization failed",
                meta([("error", error.message.as_str().into())]),
            );
            if let Some(degraded) = on_degraded {
                degraded(&describe_loss(&format!(
                    "initialization failed — {}",
                    error.message
                )));
            }
            SupervisorStageResult::default()
        }
    }
}

fn build_supervisor(
    params: SupervisorStageParams,
    deps: &SupervisorStageDeps,
    decomposer: Rc<dyn StageDecomposer>,
) -> Result<Rc<SupervisorBrain>, AppError> {
    let providers = params.provider_manager;
    let config = &params.config.supervisor;

    let wanted = config.triage_provider.as_str();
    let resolved = match providers.by_name(wanted) {
        Some(found) => Ok(Some(found)),
        // A strict chain refuses a triage provider outside it by name; triage on the chain
        // rather than losing it.
        None if !providers.allows(wanted) => providers.on_chain().map(Some),
        None => Ok(None),
    };
    let triage = resolved.unwrap_or_else(|_| {
        let _ = params.logger.warn(
            "Supervisor triage provider not available, using heuristic-only matching",
            meta([("triageProvider", wanted.into())]),
        );
        None
    });

    let capability_matcher = match &deps.create_capability_matcher {
        Some(create) => create(triage)?,
        None => Rc::new(CapabilityMatcher::new(triage)),
    };

    let descriptors = match &deps.build_provider_descriptors {
        Some(build) => build(&*providers),
        None => build_provider_descriptors(&*providers),
    };

    // Liveness is asked at assignment time: a provider that dies an hour into a run stops
    // being given goals.
    let provider_assigner = Rc::new(ProviderAssigner::new(
        descriptors.clone(),
        registry_liveness(Some(params.health.clone())),
        Some(supervisor_node_choice(providers.clone())),
    ));
    let verify_node = create_supervisor_node_verifier(
        providers.clone(),
        params.health.clone(),
        Some(params.config.streaming_enabled),
    );

    // What the decomposer needs to cut a plan to the resources there are.
    let names: Vec<String> = descriptors.iter().map(|d| d.name.clone()).collect();
    let count = names.len() as f64;
    let health = params.health;
    let mut context = DecompositionContext::new(count);
    context.live_provider_count = Some(Rc::new(move || {
        let live = names
            .iter()
            .filter(|name| health.is_available(name))
            .count();
        live.max(1) as f64
    }));
    context.max_total_nodes = Some(if count <= 1.0 { 8.0 } else { 12.0 });
    context.provider_strengths =
        provider_strengths_summary(descriptors.first().map(|d| d.name.as_str()))
            .map(JsString::from);
    context.framework_knowledge = params.get_framework_knowledge;
    context.project_inventory = params.get_project_inventory;
    // The original asks once more, for a context window the decomposer's context does not
    // carry here.
    if let Some(primary) = descriptors.first() {
        providers.capabilities(&primary.name, Some(&primary.model));
    }
    decomposer.set_context(context);

    let options = SupervisorBrainOptions {
        config: config.clone(),
        decomposer,
        capability_matcher,
        provider_assigner,
        event_emitter: None,
        verify_node: Some(verify_node),
        goal_storage: None,
    };
    let brain = match &deps.create_supervisor_brain {
        // A replacement is not handed the goal store.
        Some(create) => create(options),
        None => Rc::new(SupervisorBrain::new(SupervisorBrainOptions {
            goal_storage: params.goal_storage,
            ..options
        })),
    };

    let _ = params.logger.info(
        "Supervisor Brain initialized",
        meta([
            (
                "complexityThreshold",
                config.complexity_threshold.as_str().into(),
            ),
            ("maxParallelNodes", config.max_parallel_nodes.into()),
            ("verificationMode", config.verification_mode.as_str().into()),
            ("availableProviders", count.into()),
        ]),
    );

    Ok(brain)
}
