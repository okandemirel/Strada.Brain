//! `src/core/bootstrap-stages/stage-supervisor.test.ts`.

#![allow(clippy::unwrap_used)]

mod w10_boot1b_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_app::core::bootstrap_stages::stage_supervisor::{
    StageDecomposer, SupervisorProviders, SupervisorStageDeps, SupervisorStageParams,
    SupervisorStageResult, initialize_supervisor_stage,
};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::providers::provider_types::ProviderExecutionCandidate;
use sb_contracts::goals::types::GoalTree;
use sb_goals::goals::decompose::decomposer::DecomposeOptions;
use sb_goals::goals::decompose::prompt::DecompositionContext;
use sb_js::JsString;
use sb_orchestrate::supervisor::supervisor_brain::SupervisorDecomposer;
use sb_orchestrate::supervisor::supervisor_verification::VerifierProviders;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::selection::model_selector::PickedProviders;
use sb_rt::Task;
use w10_boot1b_support::config;

struct Chain;

#[async_trait::async_trait(?Send)]
impl IAIProvider for Chain {
    fn name(&self) -> String {
        "chain(opencode->opencode2)".to_owned()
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

#[derive(Default)]
struct Providers {
    excluded: Option<&'static str>,
    chain: Option<Rc<dyn IAIProvider>>,
    chain_asked: Cell<usize>,
}

impl PickedProviders for Providers {}

impl VerifierProviders for Providers {
    fn list_execution_candidates(
        &self,
        _: Option<&str>,
    ) -> Option<Result<Vec<(String, Option<String>)>, AppError>> {
        None
    }
    fn get_provider_by_name(
        &self,
        _: &str,
        _: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(None)
    }
    fn get_primary_provider_by_name(
        &self,
        _: &str,
        _: Option<&str>,
    ) -> Option<Result<Option<Rc<dyn IAIProvider>>, AppError>> {
        None
    }
    fn allows_provider(&self, _: &str) -> Option<bool> {
        None
    }
}

impl SupervisorProviders for Providers {
    fn routable(&self) -> Vec<ProviderExecutionCandidate> {
        Vec::new()
    }
    fn capabilities(&self, _: &str, _: Option<&str>) -> Option<ProviderCapabilities> {
        None
    }
    fn by_name(&self, _: &str) -> Option<Rc<dyn IAIProvider>> {
        None
    }
    fn allows(&self, name: &str) -> bool {
        self.excluded != Some(name)
    }
    fn on_chain(&self) -> Result<Rc<dyn IAIProvider>, AppError> {
        self.chain_asked.set(self.chain_asked.get() + 1);
        self.chain.clone().ok_or_else(|| AppError::new("no chain"))
    }
}

struct Decomposer;

impl SupervisorDecomposer for Decomposer {
    fn should_decompose(&self, _: &JsString) -> bool {
        false
    }
    fn decompose_proactive(
        self: Rc<Self>,
        _: String,
        _: JsString,
        _: DecomposeOptions,
    ) -> Task<Result<GoalTree, AppError>> {
        sb_rt::start(async { Err(AppError::new("not asked")) })
    }
}

impl StageDecomposer for Decomposer {
    fn set_context(&self, _: DecompositionContext) {}
}

struct Run {
    result: SupervisorStageResult,
    degraded: Vec<String>,
}

fn stage(
    enabled: bool,
    providers: Rc<Providers>,
    decomposer: bool,
    deps: &SupervisorStageDeps,
) -> Run {
    let mut config = config(&[]);
    config.supervisor.enabled = enabled;
    config.supervisor.triage_provider = "groq".to_owned();
    let degraded: Rc<RefCell<Vec<String>>> = Rc::default();
    let told = degraded.clone();
    let result = initialize_supervisor_stage(
        SupervisorStageParams {
            config: Rc::new(config),
            logger: w10_boot1b_support::logger(),
            provider_manager: providers,
            goal_decomposer: decomposer.then(|| Rc::new(Decomposer) as Rc<dyn StageDecomposer>),
            goal_storage: None,
            get_framework_knowledge: None,
            get_project_inventory: None,
            on_degraded: Some(Rc::new(move |notice: &str| {
                told.borrow_mut().push(notice.to_owned());
            })),
            health: ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
        },
        deps,
    );
    let degraded = degraded.borrow().clone();
    Run { result, degraded }
}

#[test]
fn initialize_supervisor_stage_degradation_is_reported_not_just_logged_audited_2026_09_02_reports_a_missing_goal_decomposer_through_on_degraded()
 {
    let run = stage(true, Rc::default(), false, &SupervisorStageDeps::default());
    assert!(run.result.supervisor_brain.is_none());
    assert_eq!(run.degraded.len(), 1);
    let notice = &run.degraded[0];
    assert!(notice.contains("Supervisor Brain unavailable"), "{notice}");
    assert!(notice.contains("GoalDecomposer"), "{notice}");
    // Names what is lost, so a "clean" reading is impossible.
    assert!(notice.to_lowercase().contains("direct worker"), "{notice}");
}

#[test]
fn initialize_supervisor_stage_degradation_is_reported_not_just_logged_audited_2026_09_02_reports_an_initialization_failure_through_on_degraded_with_its_cause()
 {
    let deps = SupervisorStageDeps {
        create_capability_matcher: Some(Box::new(|_| Err(AppError::new("goals.db is locked")))),
        ..SupervisorStageDeps::default()
    };
    let run = stage(true, Rc::default(), true, &deps);
    assert!(run.result.supervisor_brain.is_none());
    assert_eq!(run.degraded.len(), 1);
    assert!(run.degraded[0].contains("goals.db is locked"));
}

#[test]
fn initialize_supervisor_stage_degradation_is_reported_not_just_logged_audited_2026_09_02_stays_silent_when_the_supervisor_is_disabled_by_configuration()
 {
    let run = stage(false, Rc::default(), false, &SupervisorStageDeps::default());
    assert!(run.result.supervisor_brain.is_none());
    assert!(run.degraded.is_empty());
}

/// What the matcher was handed; `None` when it was never built.
#[allow(clippy::type_complexity)]
fn triage_for(providers: Rc<Providers>) -> Option<Option<Rc<dyn IAIProvider>>> {
    let captured: Rc<RefCell<Option<Option<Rc<dyn IAIProvider>>>>> = Rc::default();
    let kept = captured.clone();
    let deps = SupervisorStageDeps {
        create_capability_matcher: Some(Box::new(move |triage| {
            *kept.borrow_mut() = Some(triage);
            Err(AppError::new("stop after triage resolution"))
        })),
        ..SupervisorStageDeps::default()
    };
    stage(true, providers, true, &deps);
    captured.borrow().clone()
}

#[test]
fn the_triage_provider_under_a_strict_chain_triages_on_the_chain_when_the_configured_triage_provider_is_outside_it()
 {
    // A refused name is not answered with the chain, so the stage asks for the chain itself
    // instead of dropping LLM triage.
    let chain: Rc<dyn IAIProvider> = Rc::new(Chain);
    let providers = Rc::new(Providers {
        excluded: Some("groq"),
        chain: Some(chain.clone()),
        ..Providers::default()
    });
    let triage = triage_for(providers).unwrap().unwrap();
    assert!(std::ptr::addr_eq(Rc::as_ptr(&triage), Rc::as_ptr(&chain)));
}

#[test]
fn the_triage_provider_under_a_strict_chain_an_unbuildable_triage_provider_inside_the_chain_still_means_heuristic_only_triage()
 {
    let providers: Rc<Providers> = Rc::default();
    assert!(triage_for(providers.clone()).unwrap().is_none());
    assert_eq!(providers.chain_asked.get(), 0);
}
