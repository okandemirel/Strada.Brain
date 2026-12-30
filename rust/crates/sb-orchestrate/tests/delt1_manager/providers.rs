//! Which provider and model a delegation runs on, its tools, and the health gate. Where the
//! original reads the arguments of a mocked `createProvider`, the provider that was built asks
//! the network once and the request shows its endpoint and model.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::agents::multi::delegation::delegation_types::ModelTier;
use sb_providers::agents::providers::provider_health::PartialHealthConfig;
use sb_providers::agents::providers::provider_outage::set_live_chain_member_names;
use sb_rt::{date_now, sleep};

use super::basics::asks_its_provider;
use super::*;
use sb_orchestrate::agents::multi::delegation::tier_router::TierRouter;

#[test]
fn a_tier_without_an_explicit_model_uses_the_deployments_configured_model_not_the_paid_preset() {
    run(async || {
        // The original reads `getDefaultModelForProvider`; here the provider it built asks once.
        let w = world();
        w.run_with(asks_its_provider());
        let tiers = tiers_with(ModelTier::Cheap, "opencode");
        let manager = w.manager(|o| {
            o.tier_router = Rc::new(TierRouter::new(&tiers, None).unwrap());
            o.config.tiers = tiers;
            o.provider_models = Some(vec![(
                "opencode".to_owned(),
                "nemotron-3.5-lightning-free".to_owned(),
            )]);
            o.api_keys = api_keys(&["opencode"]);
        });
        let result = manager.delegate(review()).await.unwrap();
        assert_eq!(result.metadata.model, "nemotron-3.5-lightning-free");
        assert_eq!(w.sink.0.borrow()[0].1, "nemotron-3.5-lightning-free");
    });
}

/// What a delegation's own provider manager answers while its run is open: the head of its chain,
/// whom it routes to, and the chain it falls back along from `primary`.
async fn built_with(exhaustive: bool, primary: &'static str) -> (String, Vec<String>, String) {
    let w = world();
    let manager = w.manager(|o| {
        o.provider_chain = vec!["claude".to_owned(), "deepseek".to_owned()];
        o.chain_is_exhaustive = exhaustive;
        o.provider_credentials = Some(credentials(&["deepseek", "claude", "openai"]));
    });
    let seen = Rc::new(RefCell::new(None));
    let kept = seen.clone();
    w.run_with(script(move |call| {
        let built = &call.options.provider_manager;
        let active = built.get_active_info("chat-1").unwrap().unwrap();
        let routable = built.list_routable().unwrap().unwrap();
        let from = built
            .get_provider_by_name(primary, Some("invented-model"))
            .unwrap()
            .unwrap();
        *kept.borrow_mut() = Some((
            active.provider_name.unwrap(),
            routable.into_iter().map(|p| p.name).collect(),
            from.name(),
        ));
        async { Ok(completed("done")) }
    }));
    manager.delegate(review()).await.unwrap();
    seen.take().unwrap()
}

#[test]
fn is_built_on_the_operators_strict_chain_headed_by_the_tiers_provider() {
    run(async || {
        let (head, routable, from) = built_with(true, "claude").await;
        assert_eq!(head, "deepseek");
        assert_eq!(routable, ["claude", "deepseek"]);
        assert_eq!(from, "chain(claude→DeepSeek)");
    });
}

#[test]
fn is_built_exactly_as_before_when_the_chain_is_not_strict() {
    run(async || {
        let (head, routable, from) = built_with(false, "openai").await;
        assert_eq!(head, "deepseek");
        assert_eq!(routable, ["claude", "openai", "deepseek"]);
        // No operator's order: nothing stands behind the provider asked for.
        assert_eq!(from, "chain(OpenAI)");
    });
}

/// The manager with auto or fallback tiers, one delegation of `kind`, and what its provider asked.
async fn routed(
    tier: ModelTier,
    spec: &'static str,
    providers: &'static [&'static str],
    kind: &str,
) -> (String, Vec<(String, String)>) {
    let w = world();
    w.run_with(asks_its_provider());
    let tiers = tiers_with(tier, spec);
    let manager = w.manager(|o| {
        o.tier_router = Rc::new(TierRouter::new(&tiers, None).unwrap());
        o.config.tiers = tiers;
        o.api_keys = api_keys(providers);
        o.provider_credentials = Some(credentials(providers));
    });
    let result = manager
        .delegate(request(kind, "Handle this task"))
        .await
        .unwrap();
    let asked = w.sink.0.borrow().clone();
    (result.metadata.model, asked)
}

fn endpoint(url: &str, model: &str) -> (String, String) {
    (url.to_owned(), model.to_owned())
}

#[test]
fn falls_back_to_a_viable_configured_provider_when_the_tier_spec_is_unavailable() {
    run(async || {
        let (model, asked) = routed(
            ModelTier::Cheap,
            "claude:claude-sonnet-4-6-20250514",
            &["deepseek"],
            "code_review",
        )
        .await;
        assert_eq!(model, "deepseek-chat");
        assert_eq!(
            asked,
            [endpoint(
                "https://api.deepseek.com/v1/chat/completions",
                "deepseek-chat"
            )]
        );
    });
}

#[test]
fn supports_auto_tier_routing_for_premium_delegation() {
    run(async || {
        let (model, asked) = routed(
            ModelTier::Premium,
            "auto",
            &["deepseek", "openai"],
            "premium_task",
        )
        .await;
        assert_eq!(model, "gpt-5.2");
        assert_eq!(
            asked,
            [endpoint(
                "https://api.openai.com/v1/chat/completions",
                "gpt-5.2"
            )]
        );
    });
}

#[test]
fn does_not_inject_an_implicit_ollama_candidate_when_local_auto_routing_has_no_verified_local_provider()
 {
    run(async || {
        let (model, asked) = routed(ModelTier::Local, "auto", &["openai"], "local_task").await;
        assert_eq!(model, "gpt-5.2");
        assert_eq!(
            asked,
            [endpoint(
                "https://api.openai.com/v1/chat/completions",
                "gpt-5.2"
            )]
        );
    });
}

/// The names of the tools the sub-agent of a delegation at depth 1 is handed.
async fn handed(parents: &'static [&'static str]) -> Vec<String> {
    let w = world();
    let manager = w.manager(|o| o.parent_tools = tools(parents));
    let mut at_max = request("code_review", "Review at max depth");
    at_max.depth = 1.0;
    manager.delegate(at_max).await.unwrap();
    let made = w.made.borrow();
    made[0].tools.iter().map(|t| t.name()).collect()
}

#[test]
fn at_max_depth_delegate_tools_excluded_from_sub_agent() {
    run(async || {
        let names = handed(&[
            "read_file",
            "search_code",
            "delegate_code_review",
            "delegate_analysis",
        ])
        .await;
        assert!(names.iter().all(|n| !n.starts_with("delegate_")));
        assert!(!names.is_empty());
    });
}

#[test]
fn excludes_the_swarm_fan_out_tool_from_the_sub_agent_not_only_delegate() {
    run(async || {
        let names = handed(&["read_file", "delegate_code_review", "swarm_tasks"]).await;
        assert!(!names.contains(&"swarm_tasks".to_owned()));
        assert!(names.contains(&"read_file".to_owned()));
    });
}

#[test]
fn throws_on_unknown_delegation_type() {
    run(async || {
        let w = world();
        let manager = w.manager(|_| {});
        let error = refused(
            manager
                .delegate(request("nonexistent_type", "This should fail"))
                .await,
        );
        assert!(error.contains("Unknown delegation type"), "{error}");
    });
}

// ─── the provider health gate ────────────────────────────────────────────────

/// A world whose providers cool down for `ms` once down.
fn cooling(ms: f64) -> Rc<World> {
    world_with_health(PartialHealthConfig {
        down_cooldown_ms: Some(ms),
        ..PartialHealthConfig::default()
    })
}

fn take_down(w: &World, names: &[&str]) {
    for _ in 0..5 {
        for name in names {
            w.health.record_failure(name, "HTTP 529 overloaded");
        }
    }
}

const COOLDOWN: &str = "All providers are in cooldown";

#[test]
fn rejects_delegation_when_all_tracked_providers_are_down() {
    run(async || {
        let w = cooling(10.0 * 60_000.0);
        take_down(&w, &["deepseek", "claude"]);
        let error = refused(w.manager(|_| {}).delegate(review()).await);
        assert!(error.contains(COOLDOWN), "{error}");
    });
}

#[test]
fn does_not_hard_abort_when_all_providers_are_down_but_recovery_is_imminent() {
    run(async || {
        let w = cooling(5_000.0);
        take_down(&w, &["deepseek", "claude"]);
        assert!(w.health.are_all_unavailable());
        assert!(
            w.health
                .suggest_recovery_wait_ms(date_now(), None)
                .is_some()
        );
        if let Err(error) = w.manager(|_| {}).delegate(review()).await {
            assert!(!error.message.contains(COOLDOWN), "{}", error.message);
        }
    });
}

#[test]
fn hard_aborts_when_all_providers_are_down_and_recovery_is_not_imminent() {
    run(async || {
        let w = cooling(10.0 * 60_000.0);
        take_down(&w, &["deepseek", "claude"]);
        assert_eq!(w.health.suggest_recovery_wait_ms(date_now(), None), None);
        let error = refused(w.manager(|_| {}).delegate(review()).await);
        assert!(error.contains(COOLDOWN), "{error}");
    });
}

#[test]
fn scopes_the_recovery_probe_to_live_chain_members_not_every_tracked_entry() {
    run(async || {
        set_live_chain_member_names(&["deepseek".to_owned()]);
        // The longest cooldown a failure gives is 10 min (the original writes 8 h into the
        // entry). `kimi` went down first, so it has 30 s of it left.
        let minutes = 10.0 * 60_000.0;
        let w = cooling(minutes);
        take_down(&w, &["kimi"]);
        sleep(minutes - 30_000.0).await;
        take_down(&w, &["deepseek"]);
        let now = date_now();
        assert!(w.health.suggest_recovery_wait_ms(now, None).is_some());
        let members = ["deepseek".to_owned()];
        assert_eq!(w.health.suggest_recovery_wait_ms(now, Some(&members)), None);
        let error = refused(w.manager(|_| {}).delegate(review()).await);
        set_live_chain_member_names(&[]);
        assert!(error.contains(COOLDOWN), "{error}");
    });
}

#[test]
fn allows_delegation_when_at_least_one_provider_is_healthy() {
    run(async || {
        let w = world();
        take_down(&w, &["deepseek"]);
        w.health.record_failure("claude", "transient error");
        w.health.record_success(
            "claude",
            sb_providers::agents::providers::provider_health::SuccessKind::Real,
        );
        w.manager(|_| {}).delegate(review()).await.unwrap();
    });
}

#[test]
fn allows_delegation_when_no_providers_are_tracked_yet() {
    run(async || {
        let w = world();
        w.manager(|_| {}).delegate(review()).await.unwrap();
    });
}

#[test]
fn is_delegation_provider_available_returns_false_for_down_providers() {
    run(async || {
        let w = world();
        take_down(&w, &["deepseek"]);
        let manager = w.manager(|o| o.api_keys = api_keys(&["deepseek"]));
        assert!(manager.delegate(review()).await.is_err());
    });
}
