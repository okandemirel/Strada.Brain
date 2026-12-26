//! `src/agents/orchestrator-supervisor-routing.test.ts`.

#![allow(clippy::unwrap_used)]

mod a_common;

use std::rc::Rc;

use a_common::*;
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionRole, RoutingDecision, RoutingPreset, TaskClassification,
    TaskCriticality, TaskType,
};
use sb_contracts::agents::providers::provider_core_interface::TokenUsage;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_kernel::agent_core::routing::provider_router::{
    AvailableProvider as RouterProvider, ProviderManagerRef, ProviderRouter, ProviderRouterOptions,
};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::selection::model_selector::{
    ActiveInfo, AvailableProvider, PickedProviders,
};
use sb_security::security::rate_limiter::{RateLimitOptions, RateLimiter};
use sb_turn::agents::orchestrator_supervisor_routing::*;

type Lookup = Calls<(String, Option<String>)>;

/// A provider manager with only the methods a case gives it.
#[derive(Default)]
struct Manager {
    active: Option<ActiveInfo>,
    /// `getProvider`: absent, it throws.
    current: Option<Result<Rc<dyn IAIProvider>, &'static str>>,
    by_name: Vec<(&'static str, Rc<dyn IAIProvider>)>,
    by_name_calls: Lookup,
    /// `getPrimaryProviderByName` builds any name but these; absent with `None`.
    primary_but: Option<Vec<&'static str>>,
    available: Vec<AvailableProvider>,
    routable: Option<Vec<AvailableProvider>>,
}

impl PickedProviders for Manager {
    fn get_active_info(&self, _: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(self.active.clone())
    }

    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(self.available.clone())
    }
}

impl RoutingProviders for Manager {
    fn get_provider(&self, _: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        match &self.current {
            Some(Ok(provider)) => Ok(Rc::clone(provider)),
            Some(Err(message)) => {
                let mut error = AppError::new(*message);
                error.code = Some("HARD_PIN_UNAVAILABLE".to_owned());
                Err(error)
            }
            None => Err(AppError::new("getProvider is not a function")),
        }
    }

    fn get_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        self.by_name_calls
            .borrow_mut()
            .push((name.to_owned(), model.map(str::to_owned)));
        Ok(self
            .by_name
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, provider)| Rc::clone(provider)))
    }

    fn get_primary_provider_by_name(
        &self,
        name: &str,
        _: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(self
            .primary_but
            .as_ref()
            .filter(|refused| !refused.contains(&name))
            .map(|_| provider(name)))
    }

    fn list_routable(&self) -> Result<Option<Vec<AvailableProvider>>, AppError> {
        Ok(self.routable.clone())
    }
}

/// A router that answers one thing, and keeps what is asked and recorded.
#[derive(Default)]
struct Router {
    fails: bool,
    resolved: Calls<()>,
    recorded: Calls<RoutingDecision>,
}

impl ProviderRouting for Router {
    fn resolve(
        &self,
        _: TaskClassification,
        _: Option<&str>,
        _: RoutingRequest<'_>,
    ) -> Result<RoutedProvider, AppError> {
        self.resolved.borrow_mut().push(());
        if self.fails {
            return Err(AppError::new("catalog unavailable"));
        }
        Ok(RoutedProvider {
            provider: "openai".to_owned(),
            model: Some("gpt-x".to_owned()),
            reason: "best coder".to_owned(),
            assignment_version: None,
        })
    }

    fn record_decision(&self, decision: RoutingDecision) -> Result<(), AppError> {
        self.recorded.borrow_mut().push(decision);
        Ok(())
    }
}

struct Classifies(TaskClassification);

impl TaskClassifying for Classifies {
    fn classify(&self, _: &str) -> TaskClassification {
        self.0
    }
}

fn health() -> ProviderHealthRegistry {
    ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default())
}

fn context(
    manager: Manager,
    router: Option<Rc<dyn ProviderRouting>>,
    task: TaskClassification,
) -> SupervisorRoutingContext {
    SupervisorRoutingContext {
        provider_manager: Rc::new(manager),
        provider_router: router,
        model_intelligence: None,
        metrics: None,
        rate_limiter: None,
        task_classifier: Rc::new(Classifies(task)),
        health: health(),
    }
}

fn medium(kind: TaskType) -> TaskClassification {
    task(kind, TaskCriticality::Medium)
}

fn active(name: &str, model: &str, mode: Option<&str>) -> Option<ActiveInfo> {
    Some(ActiveInfo {
        provider_name: Some(name.to_owned()),
        model: Some(model.to_owned()),
        selection_mode: mode.map(str::to_owned),
    })
}

fn listed(names: &[&str]) -> Vec<AvailableProvider> {
    names
        .iter()
        .map(|name| AvailableProvider {
            name: (*name).to_owned(),
            default_model: None,
        })
        .collect()
}

fn lookup(
    manager: Manager,
    name: Option<&str>,
    fallback: &Rc<dyn IAIProvider>,
    model: Option<&str>,
) -> NamedProvider {
    let ctx = context(manager, None, medium(TaskType::Planning));
    get_provider_by_name_or_fallback(&ctx, name, "qwen", fallback, model).unwrap()
}

fn assign(
    ctx: &SupervisorRoutingContext,
    role: ExecutionRole,
    task: TaskClassification,
    phase: ExecutionPhase,
    identity_key: &str,
    fallback_name: &str,
    fallback_provider: &Rc<dyn IAIProvider>,
) -> SupervisorAssignment {
    resolve_supervisor_assignment(
        ctx,
        &SupervisorAssignmentRequest {
            role,
            task,
            phase: Some(phase.as_str()),
            identity_key,
            fallback_name,
            fallback_provider,
            task_description: None,
            project_world_fingerprint: None,
        },
    )
    .unwrap()
}

#[test]
fn canonicalizes_provider_display_labels_before_assignment_metadata_is_built() {
    let kimi = provider("kimi");
    let fallback = provider("chain(qwen->kimi)");
    let resolved = lookup(
        Manager {
            by_name: vec![("kimi", Rc::clone(&kimi))],
            ..Manager::default()
        },
        Some("Kimi (Moonshot)"),
        &fallback,
        None,
    );

    assert_eq!(resolved.provider_name, "kimi");
    assert!(same(&resolved.provider, &kimi));
}

#[test]
fn uses_the_canonical_fallback_provider_name_instead_of_the_raw_provider_instance_label() {
    let fallback = provider("chain(qwen->kimi)");
    let resolved = lookup(Manager::default(), None, &fallback, None);

    assert_eq!(resolved.provider_name, "qwen");
    assert!(same(&resolved.provider, &fallback));
}

#[test]
fn threads_the_resolved_modelid_through_to_getproviderbyname() {
    let kimi = provider("kimi");
    let fallback = provider("chain(qwen->kimi)");
    let manager = Manager {
        by_name: vec![("kimi", Rc::clone(&kimi))],
        ..Manager::default()
    };
    let asked = Rc::clone(&manager.by_name_calls);
    let resolved = lookup(
        manager,
        Some("Kimi (Moonshot)"),
        &fallback,
        Some("kimi-long-context"),
    );

    assert!(
        asked
            .borrow()
            .contains(&("kimi".to_owned(), Some("kimi-long-context".to_owned())))
    );
    assert!(same(&resolved.provider, &kimi));
}

#[test]
fn falls_back_to_the_current_worker_when_the_hard_pinned_provider_can_no_longer_be_built() {
    let task = medium(TaskType::Planning);
    let fallback = provider("openai");
    let ctx = context(
        Manager {
            active: active("claude", "claude-sonnet-4-6", Some("strada-hard-pin")),
            current: Some(Err("hard pin unavailable")),
            ..Manager::default()
        },
        None,
        task,
    );

    let assignment = assign(
        &ctx,
        ExecutionRole::Planner,
        task,
        ExecutionPhase::Planning,
        "chat:web:1",
        "openai",
        &fallback,
    );

    assert_eq!(assignment.provider_name, "openai");
    assert!(same(&assignment.provider, &fallback));
    assert_eq!(
        assignment.reason,
        "hard-pinned provider unavailable, reusing the current worker"
    );
}

#[test]
fn names_the_assignment_after_the_fallback_that_actually_runs_with_the_fallbacks_model() {
    let task = medium(TaskType::CodeGeneration);
    let fallback = provider("qwen");
    let ctx = context(
        Manager {
            active: active("qwen", "qwen3-coder", None),
            ..Manager::default()
        },
        Some(Rc::new(Router::default())),
        task,
    );

    let assignment = assign(
        &ctx,
        ExecutionRole::Executor,
        task,
        ExecutionPhase::Executing,
        "chat:web:1",
        "qwen",
        &fallback,
    );

    assert!(same(&assignment.provider, &fallback));
    assert_eq!(assignment.provider_name, "qwen");
    assert_eq!(assignment.model_id.as_deref(), Some("qwen3-coder"));
    assert!(assignment.reason.contains("'openai' is unavailable"));
}

#[test]
fn the_lookup_reports_the_fallbacks_name_when_it_falls_back() {
    let fallback = provider("qwen");
    let resolved = lookup(Manager::default(), Some("openai"), &fallback, Some("gpt-x"));

    assert_eq!(resolved.provider_name, "qwen");
    assert!(same(&resolved.provider, &fallback));
    assert!(resolved.used_fallback);
}

fn executor(name: &str) -> SupervisorAssignment {
    SupervisorAssignment {
        role: ExecutionRole::Executor,
        provider_name: name.to_owned(),
        model_id: None,
        provider: provider(name),
        reason: String::new(),
        trace_source: None,
        assignment_version: None,
        catalog_version: None,
        served_by: None,
        substitution: None,
    }
}

#[test]
fn consensus_does_not_pass_the_current_provider_off_as_the_alternate_reviewer() {
    let current = executor("qwen");
    let ctx = context(
        Manager {
            // The primary lookup builds nothing.
            primary_but: None,
            available: listed(&["qwen", "openai"]),
            ..Manager::default()
        },
        None,
        medium(TaskType::Planning),
    );

    assert!(
        resolve_consensus_review_assignment(&ctx, &current, &current, "chat:web:1")
            .unwrap()
            .is_none()
    );
}

#[test]
fn consensus_picks_the_alternate_reviewer_from_the_strict_chain_not_from_every_credential() {
    let current = executor("opencode");
    let ctx = context(
        Manager {
            primary_but: Some(vec!["openai"]),
            available: listed(&["openai", "opencode", "opencode2"]),
            routable: Some(listed(&["opencode", "opencode2"])),
            ..Manager::default()
        },
        None,
        medium(TaskType::Planning),
    );

    let reviewer = resolve_consensus_review_assignment(&ctx, &current, &current, "chat:web:1")
        .unwrap()
        .unwrap();
    assert_eq!(reviewer.provider_name, "opencode2");
    assert_eq!(reviewer.provider.name(), "opencode2");
}

struct Catalog;

impl ProviderManagerRef for Catalog {
    fn list_available(&self) -> Result<Vec<RouterProvider>, AppError> {
        Ok([("kimi", "Kimi"), ("qwen", "Qwen")]
            .iter()
            .map(|(name, label)| RouterProvider {
                name: (*name).to_owned(),
                label: (*label).to_owned(),
                default_model: format!("{name}-model"),
                ..RouterProvider::default()
            })
            .collect())
    }
}

#[test]
fn a_soft_preference_is_routed_and_the_router_records_every_roles_decision_for_the_identity() {
    run(async {
        let task = medium(TaskType::CodeGeneration);
        let kimi = provider("kimi");
        let router = Rc::new(ProviderRouter::new(
            Rc::new(Catalog),
            RoutingPreset::Balanced,
            ProviderRouterOptions::default(),
        ));
        let ctx = context(
            Manager {
                active: active("kimi", "kimi-model", Some("strada-preference-bias")),
                by_name: vec![("kimi", Rc::clone(&kimi)), ("qwen", provider("qwen"))],
                available: ["kimi", "qwen"]
                    .iter()
                    .map(|name| AvailableProvider {
                        name: (*name).to_owned(),
                        default_model: Some(format!("{name}-model")),
                    })
                    .collect(),
                ..Manager::default()
            },
            Some(Rc::clone(&router) as Rc<dyn ProviderRouting>),
            task,
        );

        build_supervisor_execution_strategy(&ctx, "write the module", "user-1", &kimi, None)
            .unwrap();

        let decided: Vec<&str> = router
            .get_recent_decisions(10.0, Some("user-1"))
            .iter()
            .map(|d| d.task.r#type.as_str())
            .collect();
        assert_eq!(
            decided,
            [
                "planning",
                "code-generation",
                "code-review",
                "simple-question"
            ]
        );
    });
}

#[test]
fn an_explicit_hard_pin_is_recorded_once_per_turn_without_asking_the_router() {
    run(async {
        let task = medium(TaskType::CodeGeneration);
        let router = Router::default();
        let (resolved, recorded) = (Rc::clone(&router.resolved), Rc::clone(&router.recorded));
        let ctx = context(
            Manager {
                active: active("kimi", "kimi-max", Some("strada-hard-pin")),
                ..Manager::default()
            },
            Some(Rc::new(router)),
            task,
        );

        build_supervisor_execution_strategy(
            &ctx,
            "write the module",
            "user-1",
            &provider("kimi"),
            None,
        )
        .unwrap();

        assert!(resolved.borrow().is_empty());
        let recorded = recorded.borrow();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].provider, "kimi");
        assert_eq!(recorded[0].identity_key.as_deref(), Some("user-1"));
        assert_eq!(recorded[0].reason, "honored the explicit user hard pin");
        assert_eq!(recorded[0].task, task);
    });
}

#[test]
fn a_routed_pick_that_cannot_be_built_records_the_fallback_worker_that_runs_instead() {
    run(async {
        let task = medium(TaskType::CodeGeneration);
        let router = Router::default();
        let recorded = Rc::clone(&router.recorded);
        let ctx = context(
            Manager {
                active: active("qwen", "qwen3-coder", None),
                ..Manager::default()
            },
            Some(Rc::new(router)),
            task,
        );

        assign(
            &ctx,
            ExecutionRole::Executor,
            task,
            ExecutionPhase::Executing,
            "user-1",
            "qwen",
            &provider("qwen"),
        );

        let recorded = recorded.borrow();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].provider, "qwen");
        assert_eq!(recorded[0].identity_key.as_deref(), Some("user-1"));
        assert_eq!(recorded[0].task, task);
        assert!(recorded[0].reason.contains("'openai' is unavailable"));
    });
}

#[test]
fn a_router_failure_records_the_fallback_worker() {
    run(async {
        let task = medium(TaskType::CodeGeneration);
        let router = Router {
            fails: true,
            ..Router::default()
        };
        let recorded = Rc::clone(&router.recorded);
        let ctx = context(Manager::default(), Some(Rc::new(router)), task);

        let assignment = assign(
            &ctx,
            ExecutionRole::Executor,
            task,
            ExecutionPhase::Executing,
            "user-1",
            "qwen",
            &provider("qwen"),
        );

        assert_eq!(assignment.provider_name, "qwen");
        assert!(recorded.borrow().iter().any(|d| d.provider == "qwen"
            && d.identity_key.as_deref() == Some("user-1")
            && d.reason == "routing fallback, reusing the current worker"));
    });
}

fn limiter() -> RateLimiter {
    // The limiter logs what it records, and needs a logger to exist.
    let log = std::env::temp_dir().join(format!("sb-turn-a-routing-{}.log", std::process::id()));
    sb_log::create_logger("error", &log.to_string_lossy()).unwrap();
    // Nothing reaches "error" here: the file made with the logger is not needed.
    let _ = std::fs::remove_file(&log);
    RateLimiter::new(RateLimitOptions::default(), None).unwrap()
}

fn record(
    limiter: &RateLimiter,
    provider_name: &str,
    [input_tokens, output_tokens]: [f64; 2],
    cache_read_input_tokens: Option<f64>,
    model: &str,
) {
    let usage = TokenUsage {
        input_tokens,
        output_tokens,
        total_tokens: input_tokens + output_tokens,
        cache_read_input_tokens,
        ..TokenUsage::default()
    };
    record_provider_usage(
        None,
        Some(limiter),
        provider_name,
        Some(&usage),
        None,
        Some(model),
    )
    .unwrap();
}

#[test]
fn hands_the_cached_share_of_the_prompt_to_the_rate_limiter_priced_like_the_ledger_audit_03_2_d21()
{
    run(async {
        let plain = limiter();
        record(&plain, "claude", [1e6, 0.0], None, "claude-sonnet-5");
        let cached = limiter();
        record(&cached, "claude", [1e6, 0.0], Some(1e6), "claude-sonnet-5");
        let full = plain.get_snapshot().cost_today;
        assert!(full > 0.0);
        assert!((cached.get_snapshot().cost_today - full * 0.1).abs() < 5e-7);
    });
}

#[test]
fn hands_the_routed_model_id_to_the_rate_limiter_so_a_free_model_costs_0() {
    run(async {
        let limiter = limiter();
        record(&limiter, "opencode", [1e6, 1e6], None, "grok-code-free");

        let snapshot = limiter.get_snapshot();
        assert_eq!(snapshot.tokens_today, 2e6);
        assert_eq!(snapshot.cost_today, 0.0);
    });
}

#[test]
fn still_bills_a_paid_model_routed_through_the_same_path() {
    run(async {
        let limiter = limiter();
        record(&limiter, "opencode", [1e6, 0.0], None, "qwen3.6-plus");
        assert!((limiter.get_snapshot().cost_today - 0.6).abs() < 5e-6);
    });
}
