//! `agents/context-ceilings.test.ts`, `providers/provider-catalog.test.ts` and
//! `providers/validate-configured-model.test.ts`. The ceiling store is the thread's, and each
//! test has its own thread.
#![allow(clippy::unwrap_used, clippy::float_cmp)]

mod common;

use std::rc::Rc;

use common::isolated;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_preferences::ProviderSelectionMode;
use sb_contracts::agents::providers::provider_types::{
    ProviderActiveInfo, ProviderExecutionCandidate, RefreshResult, RefreshSource,
};
use sb_js::json::{self, Value};
use sb_providers::agents::context_ceilings::*;
use sb_providers::agents::providers::provider_catalog::*;
use sb_providers::agents::providers::validate_configured_model::*;
use sb_replay::TempDir;
use sb_rt::{date_now, start};

// ── context-ceilings.test.ts ───────────────────────────────────────────────

fn store() -> (TempDir, String) {
    let dir = TempDir::new().unwrap();
    let path = dir.join("context-ceilings.json");
    configure_context_ceiling_store(Some(&path));
    (dir, path)
}

fn scope(model: &str) -> CeilingScope<'_> {
    CeilingScope {
        model: Some(model),
        declared_window: None,
    }
}

fn planned(model: &str) -> CeilingScope<'_> {
    CeilingScope {
        model: Some(model),
        declared_window: Some(128_000.0),
    }
}

fn record(provider: &str, tokens: f64) -> Option<f64> {
    record_context_ceiling(provider, tokens, None, CeilingScope::default())
}

fn window(provider: &str, declared: f64) -> EffectiveWindow {
    effective_context_window(provider, declared, CeilingScope::default(), None)
}

fn declared(window: f64) -> EffectiveWindow {
    EffectiveWindow {
        window,
        learned: None,
    }
}

fn learned(window: f64) -> EffectiveWindow {
    EffectiveWindow {
        window,
        learned: Some(window),
    }
}

#[test]
fn a_hung_57k_turn_lowers_the_planning_window_below_the_declared_128k_and_only_ever_downwards() {
    isolated(|| async {
        let (_dir, _) = store();
        assert_eq!(window("opencode (zen/go)", 128_000.0), declared(128_000.0));
        assert_eq!(
            record_context_ceiling(
                "opencode (zen/go)",
                57_000.0,
                Some(date_now()),
                CeilingScope::default()
            ),
            Some((57_000.0 * CONTEXT_CEILING_SHRINK).floor())
        );
        assert_eq!(window("OpenCode (zen/go)", 128_000.0), learned(45_600.0));
        assert_eq!(record("opencode (zen/go)", 70_000.0), None);
        assert_eq!(window("opencode (zen/go)", 128_000.0).window, 45_600.0);
        assert_eq!(
            record("opencode (zen/go)", 9_000.0),
            Some(CONTEXT_CEILING_MIN_TOKENS)
        );
        assert_eq!(window("opencode (zen/go)", 4_096.0), declared(4_096.0));
    });
}

#[test]
fn persists_beside_provider_health_and_is_read_back_after_a_restart_store_re_configured() {
    isolated(|| async {
        let (_dir, path) = store();
        let learned_at = date_now();
        record_context_ceiling(
            "opencode",
            50_000.0,
            Some(learned_at),
            CeilingScope::default(),
        );
        let written = json::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let entry = written.get("opencode").unwrap();
        for (field, value) in [
            ("ceiling", 40_000.0),
            ("observedTokens", 50_000.0),
            ("learnedAt", learned_at),
        ] {
            assert_eq!(entry.get(field), Some(&Value::Number(value)), "{field}");
        }
        configure_context_ceiling_store(Some(&path));
        assert_eq!(window("opencode", 128_000.0), learned(40_000.0));
        let read = read_context_ceilings(&path);
        assert_eq!(
            read.get("opencode").unwrap().get("ceiling"),
            Some(&Value::Number(40_000.0))
        );
    });
}

#[test]
fn the_display_name_and_the_assignment_name_are_one_provider_codex_2026_09_11_5_c_35() {
    isolated(|| async {
        let (_dir, _) = store();
        assert_eq!(record("OpenCode (Zen/Go)", 57_000.0), Some(45_600.0));
        assert_eq!(window("opencode", 128_000.0), learned(45_600.0));
        assert_eq!(record("claude", 50_000.0), Some(40_000.0));
        assert_eq!(window("anthropic", 200_000.0), learned(40_000.0));
    });
}

#[test]
fn an_empty_observation_records_nothing() {
    isolated(|| async {
        let (_dir, _) = store();
        assert_eq!(record("x", 0.0), None);
        assert_eq!(record("x", f64::NAN), None);
        assert_eq!(window("x", 100.0), declared(100.0));
    });
}

#[test]
fn a_hang_on_model_a_does_not_shrink_model_b_of_the_same_provider() {
    isolated(|| async {
        let (_dir, _) = store();
        assert_eq!(
            record_context_ceiling("openai", 60_000.0, Some(date_now()), planned("gpt-small")),
            Some(48_000.0)
        );
        assert_eq!(
            effective_context_window("openai", 128_000.0, scope("gpt-small"), None),
            learned(48_000.0)
        );
        assert_eq!(
            effective_context_window("openai", 1_000_000.0, scope("gpt-huge"), None),
            declared(1_000_000.0)
        );
    });
}

#[test]
fn a_hang_on_a_prompt_small_for_the_declared_window_teaches_nothing() {
    isolated(|| async {
        let (_dir, _) = store();
        assert_eq!(
            record_context_ceiling("openai", 12_000.0, Some(date_now()), planned("gpt-x")),
            None
        );
        assert_eq!(
            effective_context_window("openai", 128_000.0, scope("gpt-x"), None),
            declared(128_000.0)
        );
    });
}

#[test]
fn a_ceiling_lapses_after_its_time_to_live() {
    isolated(|| async {
        let (_dir, _) = store();
        let t0 = date_now();
        record_context_ceiling("opencode", 57_000.0, Some(t0), planned("m"));
        let at = |now| effective_context_window("opencode", 128_000.0, scope("m"), Some(now));
        assert_eq!(at(t0 + 60_000.0).window, 45_600.0);
        assert_eq!(at(t0 + CONTEXT_CEILING_TTL_MS + 1.0), declared(128_000.0));
    });
}

#[test]
fn a_successful_call_larger_than_the_ceiling_lifts_it() {
    isolated(|| async {
        let (_dir, _) = store();
        record_context_ceiling("opencode", 57_000.0, Some(date_now()), planned("m"));
        let held = || effective_context_window("opencode", 128_000.0, scope("m"), None);
        note_context_answered("opencode", 40_000.0, scope("m"), None);
        assert_eq!(held().window, 45_600.0);
        note_context_answered("opencode", 70_000.0, scope("m"), None);
        assert_eq!(held(), declared(128_000.0));
    });
}

// ── provider-catalog.test.ts ───────────────────────────────────────────────

#[derive(Default)]
struct Source {
    candidates: Vec<ProviderExecutionCandidate>,
}

impl ProviderCatalogSource for Source {
    fn list_execution_candidates(
        &self,
        _identity_key: Option<&str>,
    ) -> Result<Vec<ProviderExecutionCandidate>, AppError> {
        Ok(self.candidates.clone())
    }

    fn get_active_info(&self, _chat_id: &str) -> Option<Result<ProviderActiveInfo, AppError>> {
        Some(Ok(ProviderActiveInfo {
            provider_name: "alpha".to_owned(),
            model: "alpha-model".to_owned(),
            is_default: false,
            selection_mode: ProviderSelectionMode::StradaPreferenceBias,
            execution_policy_note: "Strada remains the control plane.".to_owned(),
            health_status: None,
            health_error: None,
        }))
    }

    fn refresh_model_catalog(&self) -> Option<Refreshing> {
        Some(start(async {
            Ok(Some(RefreshResult {
                models_updated: 1.0,
                source: RefreshSource::Litellm,
                errors: Vec::new(),
            }))
        }))
    }
}

#[test]
fn marks_an_empty_catalog_as_stale_and_degraded() {
    isolated(|| async {
        let catalog = ProviderCatalog::new(Source::default());

        let snapshot = catalog.snapshot(Some("chat-1")).unwrap();

        assert!(snapshot.stale);
        assert!(snapshot.degraded);
        assert_eq!(snapshot.providers, Vec::new());
        assert!(snapshot.health.stale);
        assert!(snapshot.health.degraded);
    });
}

#[test]
fn surfaces_routing_metadata_for_stale_providers() {
    isolated(|| async {
        let age = 2.0 * 60.0 * 60.0 * 1000.0;
        let catalog = ProviderCatalog::new(Source {
            candidates: vec![ProviderExecutionCandidate {
                name: "alpha".to_owned(),
                label: "Alpha".to_owned(),
                default_model: "alpha-model".to_owned(),
                catalog_updated_at: Some(date_now() - age),
                catalog_freshness_score: Some(0.32),
                catalog_age_ms: Some(age),
                catalog_stale: Some(true),
                official_alignment_score: Some(0.24),
                capability_drift_reasons: Some(vec![
                    "default-model-missing-from-official-catalog".to_owned(),
                ]),
                ..ProviderExecutionCandidate::default()
            }],
        });

        let decision = catalog
            .get_routing_metadata("alpha", Some("alpha-model"), Some("chat-1"))
            .unwrap();

        assert_eq!(decision.provider, "alpha");
        assert_eq!(decision.model, "alpha-model");
        assert_eq!(decision.assignment_version, 1.0);
        assert_eq!(
            decision.reason,
            "default-model-missing-from-official-catalog"
        );
        assert!(decision.catalog.stale);
        assert!(decision.catalog.degraded);
        assert_eq!(decision.catalog.freshness_score, 0.32);
        assert_eq!(decision.catalog.alignment_score, 0.24);
    });
}

#[test]
fn increments_assignment_version_after_refresh() {
    isolated(|| async {
        let catalog = Rc::new(ProviderCatalog::new(Source::default()));
        let version = || catalog.snapshot(Some("chat-1")).unwrap().assignment_version;

        let before = version();
        catalog.refresh().await.unwrap();

        assert_eq!(version(), before + 1.0);
    });
}

// ── validate-configured-model.test.ts ──────────────────────────────────────

fn validate(provider: &str, model: &str, live: &[&str]) -> ModelValidationResult {
    let live: Vec<String> = live.iter().map(|id| (*id).to_owned()).collect();
    validate_configured_model(provider, model, &live)
}

fn fine() -> ModelValidationResult {
    ModelValidationResult {
        ok: true,
        corrected: None,
        reason: None,
    }
}

#[test]
fn returns_ok_true_with_no_correction_when_the_configured_model_is_in_the_live_list() {
    let live = ["opencode/grok-code", "opencode/glm-5"];
    assert_eq!(validate("opencode", "opencode/grok-code", &live), fine());
}

#[test]
fn returns_ok_true_for_a_namespaced_configured_model_against_a_bare_live_catalog() {
    let live = ["qwen3.6-plus", "glm-5"];
    assert_eq!(validate("opencode", "opencode/qwen3.6-plus", &live), fine());
}

#[test]
fn returns_ok_true_for_a_bare_configured_model_against_a_namespaced_live_catalog() {
    let live = ["opencode/qwen3.6-plus", "opencode/glm-5"];
    assert_eq!(validate("opencode", "qwen3.6-plus", &live), fine());
}

#[test]
fn returns_ok_false_with_a_live_corrected_model_and_a_reason_naming_provider_stale_id_when_stale() {
    let live = ["opencode/grok-code", "opencode/glm-5"];
    let result = validate("opencode", "opencode/stale-model-retired", &live);
    assert!(!result.ok);
    assert!(live.contains(&result.corrected.unwrap().as_str()));
    let reason = result.reason.unwrap();
    assert!(reason.contains("opencode/stale-model-retired"));
    assert!(reason.contains("opencode"));
}

#[test]
fn returns_ok_true_when_the_live_list_is_empty_discovery_unavailable_cannot_validate() {
    assert_eq!(
        validate("opencode", "opencode/stale-model-retired", &[]),
        fine()
    );
}

#[test]
fn prefers_a_same_family_live_model_as_the_correction_over_unrelated_ids() {
    let result = validate(
        "openai",
        "gpt-5.4",
        &["gpt-4.1-mini", "gpt-5.2", "claude-x"],
    );
    assert!(!result.ok);
    assert_eq!(result.corrected.as_deref(), Some("gpt-5.2"));
}

#[test]
fn prefers_a_same_provider_prefix_live_model_when_no_closer_family_match_exists() {
    let live = ["anthropic/claude-x", "opencode/glm-5", "openai/gpt-5"];
    let result = validate("opencode", "opencode/stale-model-retired", &live);
    assert!(!result.ok);
    assert_eq!(result.corrected.as_deref(), Some("opencode/glm-5"));
}

#[test]
fn falls_back_to_the_first_live_id_when_nothing_shares_a_prefix_family() {
    let result = validate("acme", "totally-different", &["alpha-1", "beta-2"]);
    assert!(!result.ok);
    assert_eq!(result.corrected.as_deref(), Some("alpha-1"));
}
