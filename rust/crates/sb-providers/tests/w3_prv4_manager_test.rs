//! `agents/providers/provider-manager.test.ts`. The original mocks the registry and the
//! preference store; here both are the real ones, and what the mocks recorded is read off the
//! "Provider ready" lines of a chain build and the requests the built providers send.
#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/w3_prv4_manager.rs"]
mod manager;

use std::rc::Rc;

use common::chain::*;
use manager::*;
use sb_config::config::config_types::types::providers::AnthropicAuthMode;
use sb_contracts::agents::providers::provider_health::ProviderHealthStatus;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::providers::provider_source_registry::{
    ProviderOfficialSignal, ProviderOfficialSnapshot, ProviderSignalKind,
};
use sb_contracts::agents::providers::provider_types::{ProviderActiveInfo, ProviderCatalogHealth};
use sb_js::JsString;
use sb_providers::agents::providers::claude::DEFAULT_CLAUDE_MODEL;
use sb_providers::agents::providers::provider_manager::ModelCatalogLookup;
use sb_providers::agents::providers::provider_registry::ProviderCredential;
use sb_rt::{date_now, idle, set_timeout, sleep};

const NOTE: &str = "Strada remains the control plane. This selection biases routing toward the preferred provider/model, but planning, execution, review, and synthesis may still route dynamically unless an explicit hard pin is requested.";
const PIN_NOTE: &str = "Strada remains the control plane, but this conversation is hard-pinned to the selected provider/model. Planning, execution, review, and synthesis must stay on that provider until the pin is removed.";
const KIMI: &str = "Kimi (Moonshot)";
const QWEN: &str = "Qwen (Alibaba)";

fn info(provider: &str, model: &str, is_default: bool, pinned: bool) -> ProviderActiveInfo {
    ProviderActiveInfo {
        provider_name: provider.to_owned(),
        model: model.to_owned(),
        is_default,
        selection_mode: if pinned { PIN } else { BIAS },
        execution_policy_note: if pinned { PIN_NOTE } else { NOTE }.to_owned(),
        health_status: None,
        health_error: None,
    }
}

fn members(list: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs(list)
}

fn kimi_then_qwen() -> String {
    format!("chain({KIMI}→{QWEN})")
}

async fn say(provider: &dyn IAIProvider) {
    let _ = provider
        .chat(&JsString::from("s"), user("hi"), Vec::new(), None)
        .await;
}

/// A catalog that lists these ids and, when set, has these official words and health.
#[derive(Default)]
struct Catalog {
    models: Vec<&'static str>,
    official: Option<ProviderOfficialSnapshot>,
    health: Option<ProviderCatalogHealth>,
}

impl ModelCatalogLookup for Catalog {
    fn get_provider_models(&self, _provider: &str) -> Vec<String> {
        names(&self.models)
    }
    fn get_provider_official_snapshot(&self, _provider: &str) -> Option<ProviderOfficialSnapshot> {
        self.official.clone()
    }
    fn get_catalog_health(&self, _provider: &str) -> Option<ProviderCatalogHealth> {
        self.health
    }
}

fn listing(models: &[&'static str]) -> Option<Rc<dyn ModelCatalogLookup>> {
    Some(Rc::new(Catalog {
        models: models.to_vec(),
        ..Catalog::default()
    }))
}

fn signal(value: &str, url: &str, source: &str) -> ProviderOfficialSignal {
    ProviderOfficialSignal {
        kind: ProviderSignalKind::Model,
        title: format!("Model {value}"),
        value: value.to_owned(),
        url: url.to_owned(),
        source_label: source.to_owned(),
        tags: vec!["model".to_owned()],
    }
}

fn candidates(
    manager: &sb_providers::agents::providers::provider_manager::ProviderManager,
    chat: Option<&str>,
) -> Vec<String> {
    manager
        .list_execution_candidates(chat)
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect()
}

#[test]
fn returns_the_default_provider_when_no_chat_preference_exists() {
    world(|| async {
        let setup = Setup::new();
        let spec = two();
        let default = spec.default_provider.clone();
        let manager = setup.manager(spec);

        assert!(same(&manager.get_provider("chat-1").unwrap(), &default));
        assert_eq!(built(), []);
    });
}

#[test]
fn reports_canonical_default_provider_info_instead_of_fallback_chain_name() {
    world(|| async {
        let setup = Setup::new();
        let manager = setup.manager(two());

        assert_eq!(
            manager.get_active_info("chat-1").unwrap(),
            info("qwen", "qwen-max", true, false)
        );
    });
}

#[test]
fn wraps_a_preferred_provider_with_the_configured_fallback_chain() {
    world(|| async {
        let setup = Setup::new();
        setup
            .store()
            .set("chat-1", "kimi", Some("kimi-long-context"), BIAS)
            .unwrap();
        let manager = setup.manager(two());

        let provider = manager.get_provider("chat-1").unwrap();

        assert_eq!(
            built(),
            members(&[(KIMI, "kimi-long-context"), (QWEN, "qwen-max")])
        );
        assert_eq!(provider.name(), kimi_then_qwen());
        // Each member carries its own credential.
        setup.http.answer(|_| Some((401, "no".to_owned())));
        say(provider.as_ref()).await;
        let sent = setup.http.sent.borrow();
        for (host, name) in [("kimi.com", "kimi"), ("dashscope", "qwen")] {
            let request = sent.iter().find(|s| s.url.contains(host)).unwrap();
            let bearer = format!("Bearer {}", key(&format!("test-{name}")));
            assert_eq!(request.header("authorization"), Some(bearer.as_str()));
        }
    });
}

#[test]
fn a_strict_chain_admits_no_provider_outside_it_measured_live_2026_09_11() {
    world(|| async {
        let setup = Setup::new();
        setup
            .store()
            .set("chat-1", "minimax", Some("minimax-text"), BIAS)
            .unwrap();
        let mut spec = two();
        spec.credentials = credentials(&["qwen", "kimi", "minimax"]);
        spec.strict = true;
        let manager = setup.manager(spec);

        let provider = manager.get_provider("chat-1").unwrap();

        assert!(
            built().iter().all(|(name, _)| name != "MiniMax"),
            "{:?}",
            built()
        );
        assert!(!provider.name().contains("MiniMax"));
        assert_eq!(
            logged("info", "Requested provider is outside the strict chain").len(),
            1
        );
    });
}

#[test]
fn and_a_provider_inside_the_strict_chain_is_still_preferred() {
    world(|| async {
        let setup = Setup::new();
        setup
            .store()
            .set("chat-1", "kimi", Some("kimi-long-context"), BIAS)
            .unwrap();
        let mut spec = two();
        spec.strict = true;
        let manager = setup.manager(spec);

        let provider = manager.get_provider("chat-1").unwrap();

        assert_eq!(provider.name(), kimi_then_qwen());
        assert_eq!(
            built(),
            members(&[(KIMI, "kimi-long-context"), (QWEN, "qwen-max")])
        );
    });
}

#[test]
fn returns_a_resilient_routed_provider_with_fallbacks_behind_it() {
    world(|| async {
        let setup = Setup::new();
        let manager = setup.manager(two());

        let provider = manager.get_provider_by_name("kimi", None).unwrap();

        assert_eq!(
            built(),
            members(&[(KIMI, "kimi-for-coding"), (QWEN, "qwen-max")])
        );
        assert_eq!(provider.name(), kimi_then_qwen());
    });
}

#[test]
fn threads_per_provider_base_url_overrides_opencode_plus_ollama_into_buildproviderchain() {
    world(|| async {
        let setup = Setup::new();
        setup.http.answer(|_| Some((401, "no".to_owned())));
        // `ollama` is in the chain here so that its base URL can be seen on the wire.
        let mut spec = spec(
            credentials(&["opencode", "qwen"]),
            &[("opencode", "opencode/grok-code")],
            &["qwen", "opencode", "ollama"],
        );
        spec.ollama = Some("http://localhost:11434".to_owned());
        spec.base_urls = Some(pairs(&[("opencode", "https://opencode.ai/go/v1")]));
        let manager = setup.manager(spec);

        let provider = manager.get_provider_by_name("opencode", None).unwrap();
        say(provider.as_ref()).await;

        assert_eq!(built()[0].1, "opencode/grok-code");
        let urls: Vec<String> = setup
            .http
            .sent
            .borrow()
            .iter()
            .map(|s| s.url.clone())
            .collect();
        assert!(
            urls[0].starts_with("https://opencode.ai/go/v1/"),
            "{urls:?}"
        );
        assert!(
            urls.iter()
                .any(|u| u.starts_with("http://localhost:11434/")),
            "{urls:?}"
        );
    });
}

#[test]
fn canonicalizes_labeled_provider_names_before_preference_storage_and_direct_lookup() {
    world(|| async {
        let setup = Setup::new();
        let manager = setup.manager(two());

        manager
            .set_preference("chat-1", KIMI, Some("kimi-long-context"), None)
            .unwrap();

        assert_eq!(
            manager.get_active_info("chat-1").unwrap(),
            info("kimi", "kimi-long-context", false, false)
        );
        assert_eq!(
            manager.get_provider_by_name(KIMI, None).unwrap().name(),
            kimi_then_qwen()
        );
    });
}

#[test]
fn inherits_the_most_recent_selection_as_a_global_default_so_it_survives_profileid_churn() {
    world(|| async {
        let setup = Setup::new();
        let manager = setup.manager(two());

        manager
            .set_preference("profile-A", KIMI, Some("kimi-long-context"), None)
            .unwrap();

        let active = manager.get_active_info("profile-B-new").unwrap();
        assert_eq!(active.provider_name, "kimi");
        assert_eq!(active.model, "kimi-long-context");
        assert!(!active.is_default);
    });
}

#[test]
fn seeds_the_global_default_from_the_most_recent_existing_preference_on_startup() {
    world(|| async {
        let setup = Setup::new();
        let store = setup.store();
        store
            .set("old-profile-A", "openai", Some("gpt-5.4"), BIAS)
            .unwrap();
        // The real store orders by time, the original's stand-in by insertion.
        sleep(10.0).await;
        store
            .set("old-profile-B", "kimi", Some("kimi-for-coding"), BIAS)
            .unwrap();

        let manager = setup.manager(two());

        let active = manager.get_active_info("brand-new-profile").unwrap();
        assert_eq!(active.provider_name, "kimi");
        assert_eq!(active.model, "kimi-for-coding");
        assert!(!active.is_default);
    });
}

#[test]
fn does_not_overwrite_an_existing_global_default_when_seeding_on_startup() {
    world(|| async {
        let setup = Setup::new();
        let store = setup.store();
        store.set(GLOBAL, "openai", Some("gpt-5.5"), BIAS).unwrap();
        sleep(10.0).await;
        store
            .set("some-profile", "kimi", Some("kimi-for-coding"), BIAS)
            .unwrap();

        let manager = setup.manager(two());

        assert_eq!(
            manager
                .get_active_info("fresh-profile")
                .unwrap()
                .provider_name,
            "openai"
        );
    });
}

#[test]
fn lets_an_explicit_per_chat_preference_override_the_inherited_global_default() {
    world(|| async {
        let setup = Setup::new();
        let manager = setup.manager(two());

        manager
            .set_preference("profile-A", KIMI, Some("kimi-for-coding"), None)
            .unwrap();
        manager
            .set_preference("profile-B", "qwen", Some("qwen-max"), None)
            .unwrap();

        let of = |chat| manager.get_active_info(chat).unwrap().provider_name;
        assert_eq!(of("profile-A"), "kimi");
        assert_eq!(of("profile-B"), "qwen");
        assert_eq!(of("profile-C-fresh"), "qwen");
    });
}

#[test]
fn attaches_health_status_to_getactiveinfo_only_when_the_selected_provider_is_unhealthy() {
    world(|| async {
        let setup = Setup::new();
        let manager = setup.manager(two());
        manager
            .set_preference("chat-1", "kimi", Some("kimi-for-coding"), None)
            .unwrap();

        assert_eq!(
            manager.get_active_info("chat-1").unwrap().health_status,
            None
        );

        for _ in 0..5 {
            setup
                .health
                .record_failure("kimi", "Model kimi-for-coding not supported");
        }
        assert_eq!(setup.health.get_status("kimi"), ProviderHealthStatus::Down);

        let active = manager.get_active_info("chat-1").unwrap();
        assert_eq!(active.health_status, Some(ProviderHealthStatus::Down));
        assert!(
            active
                .health_error
                .unwrap()
                .to_string_lossy()
                .contains("not supported")
        );
    });
}

#[test]
fn reads_a_preference_saved_as_anthropic_against_the_health_claude_records_as_claude_prv_18() {
    world(|| async {
        let setup = Setup::new();
        let manager = setup.manager(spec(credentials(&["anthropic"]), &[], &["anthropic"]));
        manager
            .set_preference("chat-1", "anthropic", None, None)
            .unwrap();

        setup
            .health
            .record_quota_exhausted("claude", "HTTP 429: usage quota exhausted");

        let active = manager.get_active_info("chat-1").unwrap();
        assert_eq!(active.provider_name, "anthropic");
        assert!(active.health_status.is_some());
        assert_ne!(active.health_status, Some(ProviderHealthStatus::Healthy));
        assert!(
            active
                .health_error
                .unwrap()
                .to_string_lossy()
                .contains("quota")
        );
    });
}

#[test]
fn limits_execution_candidates_to_the_configured_default_chain() {
    world(|| async {
        let setup = Setup::new();
        let manager = setup.manager(spec(
            credentials(&["qwen", "kimi", "openai"]),
            &[
                ("qwen", "qwen-max"),
                ("kimi", "kimi-for-coding"),
                ("openai", "gpt-5.2"),
            ],
            &["qwen", "kimi"],
        ));

        assert_eq!(candidates(&manager, None), ["qwen", "kimi"]);
    });
}

#[test]
fn prepends_the_active_worker_to_the_execution_pool_when_selected_outside_the_default_chain() {
    world(|| async {
        let setup = Setup::new();
        setup
            .store()
            .set("chat-1", "openai", Some("gpt-5.2"), BIAS)
            .unwrap();
        let manager = setup.manager(spec(
            credentials(&["qwen", "kimi", "openai"]),
            &[
                ("qwen", "qwen-max"),
                ("kimi", "kimi-for-coding"),
                ("openai", "gpt-5.2"),
            ],
            &["qwen", "kimi"],
        ));

        let pool: Vec<String> = manager
            .list_execution_candidates(Some("chat-1"))
            .unwrap()
            .into_iter()
            .map(|e| format!("{}:{}", e.name, e.default_model))
            .collect();
        assert_eq!(
            pool,
            ["openai:gpt-5.2", "qwen:qwen-max", "kimi:kimi-for-coding"]
        );
    });
}

#[test]
fn falls_back_to_the_default_provider_when_resilient_chain_creation_fails() {
    world(|| async {
        let setup = Setup::new();
        setup.store().set("chat-1", "kimi", None, BIAS).unwrap();
        let mut spec = two();
        // No member can be built, so neither can the chain.
        spec.credentials = Vec::new();
        // Preferring `kimi` reorders the chain, so one has to be built.
        let default = spec.default_provider.clone();
        let manager = setup.manager(spec);

        assert!(same(&manager.get_provider("chat-1").unwrap(), &default));
        let warned = logged("warn", "Failed to create preferred provider, using default");
        assert!(
            warned
                .iter()
                .any(|l| l.meta.contains("No valid providers configured")),
            "{warned:?}"
        );
    });
}

#[test]
fn merges_official_source_features_into_provider_capabilities() {
    world(|| async {
        let setup = Setup::new();
        let manager = setup.manager(two());
        manager.set_model_catalog(Some(Rc::new(Catalog {
            official: Some(ProviderOfficialSnapshot {
                provider: "kimi".to_owned(),
                last_updated: date_now(),
                source_urls: vec!["https://official.example/kimi".to_owned()],
                signals: Vec::new(),
                feature_tags: names(&["agents", "planning"]),
            }),
            ..Catalog::default()
        })));

        let capabilities = manager
            .get_provider_capabilities("kimi", Some("kimi-for-coding"))
            .unwrap();

        let features = capabilities.special_features.unwrap();
        for tag in ["agents", "planning"] {
            assert!(features.iter().any(|f| f == tag), "{features:?}");
        }
    });
}

#[test]
fn materializes_a_direct_provider_and_singleton_execution_pool_when_hard_pinned() {
    world(|| async {
        let setup = Setup::new();
        setup
            .store()
            .set("chat-1", "kimi", Some("kimi-long-context"), PIN)
            .unwrap();
        let manager = setup.manager(two());

        let provider = manager.get_provider("chat-1").unwrap();

        assert_eq!(provider.name(), KIMI);
        assert_eq!(built(), []);
        say(provider.as_ref()).await;
        assert_eq!(setup.http.sent.borrow()[0].model(), "kimi-long-context");
        assert_eq!(
            manager.get_active_info("chat-1").unwrap(),
            info("kimi", "kimi-long-context", false, true)
        );
        assert_eq!(candidates(&manager, Some("chat-1")), ["kimi"]);
    });
}

#[test]
fn reports_the_real_default_model_for_a_claude_pinned_chat_instead_of_default_l3() {
    world(|| async {
        let setup = Setup::new();
        setup
            .store()
            .set("chat-claude", "claude", None, PIN)
            .unwrap();
        let manager = setup.manager(two());

        assert_eq!(
            manager.get_active_info("chat-claude").unwrap().model,
            DEFAULT_CLAUDE_MODEL
        );
    });
}

#[test]
fn builds_a_subscription_only_claude_seat_with_its_subscription_credential_prv_10() {
    world(|| async {
        let setup = Setup::new();
        let subscription = ProviderCredential {
            anthropic_auth_mode: Some(AnthropicAuthMode::ClaudeSubscription),
            anthropic_auth_token: Some("sub-token".to_owned()),
            ..ProviderCredential::default()
        };
        let manager = setup.manager(spec(
            vec![("claude".to_owned(), subscription)],
            &[],
            &["claude"],
        ));

        let provider = manager
            .get_primary_provider_by_name("claude", Some("claude-opus-5"))
            .unwrap();
        say(provider.as_ref()).await;

        let sent = setup.http.sent.borrow();
        assert_eq!(sent[0].header("authorization"), Some("Bearer sub-token"));
        assert_eq!(sent[0].model(), "claude-opus-5");
    });
}

#[test]
fn throws_instead_of_silently_falling_back_when_a_hard_pinned_provider_cannot_be_built_l4() {
    world(|| async {
        let setup = Setup::new();
        setup
            .store()
            .set("chat-1", "kimi", Some("kimi-long-context"), PIN)
            .unwrap();
        let mut spec = two();
        // The pinned seat's credential was removed after the pin.
        spec.credentials = credentials(&["qwen"]);
        let manager = setup.manager(spec);

        let error = manager.get_provider("chat-1").err().unwrap();
        assert!(error.message.contains("hard-pinned"), "{}", error.message);
    });
}

#[test]
fn surfaces_official_model_signals_in_the_provider_model_list_when_the_shared_catalog_lags() {
    world(|| async {
        let setup = Setup::new();
        let manager = setup.manager(spec(
            credentials(&["minimax"]),
            &[("minimax", "MiniMax-M2.7")],
            &["minimax"],
        ));
        let url = "https://platform.minimaxi.com/docs/api-reference/api-overview";
        manager.set_model_catalog(Some(Rc::new(Catalog {
            official: Some(ProviderOfficialSnapshot {
                provider: "minimax".to_owned(),
                last_updated: date_now(),
                source_urls: vec![url.to_owned()],
                signals: vec![
                    signal("MiniMax-M2.7", url, "MiniMax API overview"),
                    signal("MiniMax-M2.7-highspeed", url, "MiniMax API overview"),
                ],
                feature_tags: Vec::new(),
            }),
            ..Catalog::default()
        })));

        let providers = manager.list_available_with_models().await.unwrap();
        let minimax = providers
            .iter()
            .find(|p| p.entry.name == "minimax")
            .unwrap();

        for model in ["MiniMax-M2.7", "MiniMax-M2.7-highspeed"] {
            assert!(
                minimax.models.iter().any(|m| m == model),
                "{:?}",
                minimax.models
            );
        }
    });
}

#[test]
fn does_not_leak_the_aggregate_timeout_timer_when_models_resolve_fast() {
    world(|| async {
        let setup = Setup::new();
        let manager = setup.manager(spec(
            credentials(&["minimax"]),
            &[("minimax", "MiniMax-M2.7")],
            &["minimax"],
        ));

        // The control: an armed timer does move the clock at `idle`.
        let armed = date_now();
        set_timeout(30_000.0, || {});
        idle().await;
        assert_eq!(date_now() - armed, 30_000.0);

        let before = date_now();
        manager.list_available_with_models().await.unwrap();
        // With the clock virtual, `idle` jumps to whatever timer is still armed.
        idle().await;

        assert_eq!(date_now(), before);
    });
}

#[test]
fn surfaces_catalog_freshness_and_capability_drift_telemetry_for_execution_candidates() {
    world(|| async {
        let setup = Setup::new();
        let manager = setup.manager(spec(
            credentials(&["qwen"]),
            &[("qwen", "qwen-max")],
            &["qwen"],
        ));
        // The seat is `qwen`: the real `kimi` of the original's case does reason, its stand-in
        // did not.
        let hour = 60.0 * 60.0 * 1000.0;
        manager.set_model_catalog(Some(Rc::new(Catalog {
            official: Some(ProviderOfficialSnapshot {
                provider: "qwen".to_owned(),
                last_updated: date_now() - 2.0 * hour,
                source_urls: vec!["https://official.example/kimi".to_owned()],
                signals: vec![signal(
                    "kimi-vnext",
                    "https://official.example/kimi",
                    "Kimi official docs",
                )],
                feature_tags: names(&["reasoning", "tool-calling"]),
            }),
            health: Some(ProviderCatalogHealth {
                refresh_interval_ms: hour,
                stale: true,
                snapshot_age_ms: Some(2.0 * hour),
            }),
            ..Catalog::default()
        })));

        let candidate = manager.list_execution_candidates(None).unwrap().remove(0);

        assert!(candidate.catalog_freshness_score.unwrap() < 1.0);
        assert_eq!(candidate.catalog_stale, Some(true));
        assert!(candidate.official_alignment_score.unwrap() < 1.0);
        let reasons = candidate.capability_drift_reasons.unwrap();
        for reason in [
            "default-model-missing-from-official-catalog",
            "reasoning-not-reflected-locally",
        ] {
            assert!(reasons.iter().any(|r| r == reason), "{reasons:?}");
        }
    });
}

fn three() -> Spec {
    let mut spec = two();
    spec.credentials = credentials(&["qwen", "kimi", "minimax"]);
    spec.overrides = None;
    spec
}

#[test]
fn builds_a_resilient_provider_chain_with_a_custom_fallback_order() {
    world(|| async {
        let setup = Setup::new();
        let manager = setup.manager(three());

        let result =
            manager.build_resilient_provider_with_order(&names(&["kimi", "minimax", "qwen"]), None);

        assert!(result.is_some());
        let order: Vec<String> = built().into_iter().map(|(name, _)| name).collect();
        assert_eq!(order, [KIMI, "MiniMax", QWEN]);
    });
}

#[test]
fn returns_null_from_buildresilientproviderwithorder_when_order_is_empty() {
    world(|| async {
        let setup = Setup::new();
        let manager = setup.manager(spec(credentials(&["qwen"]), &[], &["qwen"]));

        assert!(
            manager
                .build_resilient_provider_with_order(&[], None)
                .is_none()
        );
    });
}

#[test]
fn caches_providers_from_buildresilientproviderwithorder() {
    world(|| async {
        let setup = Setup::new();
        let manager = setup.manager(three());
        let order = names(&["kimi", "qwen"]);

        let first = manager
            .build_resilient_provider_with_order(&order, None)
            .unwrap();
        let second = manager
            .build_resilient_provider_with_order(&order, None)
            .unwrap();

        assert!(same(&first, &second));
        // One build of two members.
        assert_eq!(built().len(), 2);
    });
}

// ── global-default guard against unlisted models ───────────────────────────

#[test]
fn mirrors_a_catalog_listed_model_to_the_global_default() {
    world(|| async {
        let setup = Setup::new();
        let manager = setup.manager(two());
        manager.set_model_catalog(listing(&["kimi-for-coding"]));

        manager
            .set_preference("chat-1", "kimi", Some("kimi-for-coding"), None)
            .unwrap();

        assert_eq!(setup.global(), Some(Some("kimi-for-coding".to_owned())));
    });
}

#[test]
fn does_not_mirror_an_unlisted_model_global_default_is_left_unchanged() {
    world(|| async {
        let setup = Setup::new();
        let manager = setup.manager(two());
        manager.set_model_catalog(listing(&["kimi-for-coding"]));
        manager
            .set_preference("chat-0", "kimi", Some("kimi-for-coding"), None)
            .unwrap();
        assert_eq!(setup.global(), Some(Some("kimi-for-coding".to_owned())));

        manager
            .set_preference("chat-1", "kimi", Some("kimi-ghost-pro"), None)
            .unwrap();

        assert_eq!(
            setup
                .store()
                .get("chat-1")
                .unwrap()
                .unwrap()
                .model
                .as_deref(),
            Some("kimi-ghost-pro")
        );
        assert_eq!(setup.global(), Some(Some("kimi-for-coding".to_owned())));
    });
}

#[test]
fn mirrors_when_the_catalog_is_unknown_empty_cannot_disprove() {
    world(|| async {
        let setup = Setup::new();
        let manager = setup.manager(two());
        manager.set_model_catalog(listing(&[]));

        manager
            .set_preference("chat-1", "kimi", Some("kimi-anything"), None)
            .unwrap();

        assert_eq!(setup.global(), Some(Some("kimi-anything".to_owned())));
    });
}

#[test]
fn matches_namespaced_vs_bare_model_ids_when_validating() {
    world(|| async {
        let setup = Setup::new();
        let manager = setup.manager(two());
        manager.set_model_catalog(listing(&["kimi/kimi-for-coding"]));

        manager
            .set_preference("chat-1", "kimi", Some("kimi-for-coding"), None)
            .unwrap();

        assert_eq!(setup.global(), Some(Some("kimi-for-coding".to_owned())));
    });
}

// ── auto-demote of an unresponsive model ───────────────────────────────────

fn with_global(
    setup: &Setup,
    model: &'static str,
    mode: sb_providers::agents::providers::provider_preferences::ProviderSelectionMode,
) -> Rc<sb_providers::agents::providers::provider_manager::ProviderManager> {
    let manager = setup.manager(two());
    manager.set_model_catalog(listing(&[model]));
    manager
        .set_preference("chat-1", "kimi", Some(model), Some(mode))
        .unwrap();
    assert_eq!(setup.global(), Some(Some(model.to_owned())));
    manager
}

#[test]
fn demotes_the_global_default_after_the_strike_threshold() {
    world(|| async {
        let setup = Setup::new();
        let manager = with_global(&setup, "kimi-dead", BIAS);

        manager
            .record_model_unresponsive("kimi", "kimi-dead")
            .unwrap();
        assert_eq!(setup.global(), Some(Some("kimi-dead".to_owned())));
        manager
            .record_model_unresponsive("kimi", "kimi-dead")
            .unwrap();
        assert_eq!(setup.global(), None);
    });
}

#[test]
fn does_not_demote_a_different_model() {
    world(|| async {
        let setup = Setup::new();
        let manager = with_global(&setup, "kimi-good", BIAS);

        for _ in 0..2 {
            manager
                .record_model_unresponsive("kimi", "some-other-model")
                .unwrap();
        }

        assert_eq!(setup.global(), Some(Some("kimi-good".to_owned())));
    });
}

#[test]
fn demotes_a_namespaced_global_default_on_a_bare_id_strike() {
    world(|| async {
        let setup = Setup::new();
        let manager = setup.manager(two());
        manager.set_model_catalog(listing(&["qwen3.6-plus"]));
        manager
            .set_preference("chat-1", "qwen", Some("opencode/qwen3.6-plus"), None)
            .unwrap();
        let namespaced = Some(Some("opencode/qwen3.6-plus".to_owned()));
        assert_eq!(setup.global(), namespaced);

        manager
            .record_model_unresponsive("qwen", "qwen3.6-plus")
            .unwrap();
        assert_eq!(setup.global(), namespaced);
        manager
            .record_model_unresponsive("qwen", "qwen3.6-plus")
            .unwrap();
        assert_eq!(setup.global(), None);
    });
}

#[test]
fn never_demotes_a_hard_pinned_model() {
    world(|| async {
        let setup = Setup::new();
        let manager = with_global(&setup, "kimi-pinned", PIN);

        for _ in 0..2 {
            manager
                .record_model_unresponsive("kimi", "kimi-pinned")
                .unwrap();
        }

        assert_eq!(setup.global(), Some(Some("kimi-pinned".to_owned())));
    });
}

#[test]
fn recordmodelresponsive_resets_the_strike_count() {
    world(|| async {
        let setup = Setup::new();
        let manager = with_global(&setup, "kimi-flaky", BIAS);

        manager
            .record_model_unresponsive("kimi", "kimi-flaky")
            .unwrap();
        manager.record_model_responsive("kimi", "kimi-flaky");
        manager
            .record_model_unresponsive("kimi", "kimi-flaky")
            .unwrap();

        assert_eq!(setup.global(), Some(Some("kimi-flaky".to_owned())));
    });
}

#[test]
fn demotes_a_provider_only_global_default_no_explicit_model_on_its_default_models_strikes() {
    world(|| async {
        let setup = Setup::new();
        let manager = setup.manager(two());
        manager
            .set_preference("chat-1", "kimi", None, None)
            .unwrap();
        let global = setup.store().get(GLOBAL).unwrap().unwrap();
        assert_eq!(global.provider_name, "kimi");
        assert_eq!(global.model, None);

        for _ in 0..2 {
            manager
                .record_model_unresponsive("kimi", "kimi-for-coding")
                .unwrap();
        }

        assert_eq!(setup.global(), None);
    });
}

/// The chain reports to the manager: a silent kimi is demoted after two first-response
/// timeouts, and an answer in between starts the count again.
#[test]
fn wires_the_unresponsive_callbacks_into_the_provider_chain_it_builds() {
    world(|| async {
        let setup = Setup::new();
        let mut spec = two();
        spec.timeout_ms = Some(1_000.0);
        let manager = setup.manager(spec);
        manager
            .set_preference("chat-1", "kimi", Some("kimi-for-coding"), None)
            .unwrap();
        let provider = manager.get_provider_by_name("kimi", None).unwrap();
        let silent = |http: &Http| {
            http.answer(|sent| (!sent.url.contains("kimi.com")).then(|| (200, completion("ok"))));
        };
        let listed = Some(Some("kimi-for-coding".to_owned()));

        silent(&setup.http);
        say(provider.as_ref()).await;
        assert_eq!(setup.global(), listed);
        setup.http.answer(|_| Some((200, completion("ok"))));
        say(provider.as_ref()).await;
        silent(&setup.http);
        say(provider.as_ref()).await;
        assert_eq!(setup.global(), listed, "a success ends the streak");
        say(provider.as_ref()).await;
        assert_eq!(setup.global(), None);
    });
}
