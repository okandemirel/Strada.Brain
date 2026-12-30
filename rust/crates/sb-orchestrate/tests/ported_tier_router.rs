//! `agents/multi/delegation/tier-router.test.ts`. The two `clearOverride` cases are left out
//! (W8-09).

#![allow(clippy::unwrap_used)]

use sb_contracts::agents::multi::delegation::delegation_types::ModelTier;
use sb_js::json::Value;
use sb_orchestrate::agents::multi::delegation::tier_router::{TierProviderConfig, TierRouter};
use sb_sqlite::{Db, Handle};

const SONNET: &str = "claude:claude-sonnet-4-6-20250514";

fn tier_map() -> Vec<(ModelTier, String)> {
    [
        (ModelTier::Local, "ollama:llama3.3"),
        (ModelTier::Cheap, "deepseek:deepseek-chat"),
        (ModelTier::Standard, SONNET),
        (ModelTier::Premium, "claude:claude-opus-4-6-20250514"),
    ]
    .map(|(tier, spec)| (tier, spec.to_owned()))
    .to_vec()
}

fn router() -> TierRouter {
    TierRouter::new(&tier_map(), None).unwrap()
}

fn spec(router: &TierRouter, tier: ModelTier) -> Option<String> {
    router.resolve_provider_spec(tier)
}

fn config(tier: ModelTier) -> TierProviderConfig {
    router().resolve_provider_config(tier).unwrap()
}

fn provider(name: &str, model: &str) -> TierProviderConfig {
    TierProviderConfig {
        name: name.to_owned(),
        model: model.to_owned(),
    }
}

// describe: resolveProviderSpec

#[test]
fn resolves_local_tier() {
    assert_eq!(
        spec(&router(), ModelTier::Local).as_deref(),
        Some("ollama:llama3.3")
    );
}

#[test]
fn resolves_cheap_tier() {
    assert_eq!(
        spec(&router(), ModelTier::Cheap).as_deref(),
        Some("deepseek:deepseek-chat")
    );
}

#[test]
fn resolves_standard_tier() {
    assert_eq!(
        spec(&router(), ModelTier::Standard).as_deref(),
        Some(SONNET)
    );
}

#[test]
fn resolves_premium_tier() {
    assert_eq!(
        spec(&router(), ModelTier::Premium).as_deref(),
        Some("claude:claude-opus-4-6-20250514")
    );
}

// describe: resolveProviderConfig

#[test]
fn parses_provider_model_from_spec_string() {
    assert_eq!(
        config(ModelTier::Cheap),
        provider("deepseek", "deepseek-chat")
    );
}

#[test]
fn parses_claude_provider_config() {
    assert_eq!(
        config(ModelTier::Premium),
        provider("claude", "claude-opus-4-6-20250514")
    );
}

#[test]
fn parses_ollama_provider_config() {
    assert_eq!(config(ModelTier::Local), provider("ollama", "llama3.3"));
}

// describe: getEscalationTier

#[test]
fn cheap_escalates_to_standard() {
    assert_eq!(
        router().get_escalation_tier(ModelTier::Cheap),
        Some(ModelTier::Standard)
    );
}

#[test]
fn standard_escalates_to_premium() {
    assert_eq!(
        router().get_escalation_tier(ModelTier::Standard),
        Some(ModelTier::Premium)
    );
}

#[test]
fn premium_returns_null_no_further_escalation() {
    assert_eq!(router().get_escalation_tier(ModelTier::Premium), None);
}

#[test]
fn local_returns_null_excluded_from_escalation() {
    assert_eq!(router().get_escalation_tier(ModelTier::Local), None);
}

// describe: runtime overrides (in-memory)

#[test]
fn set_override_causes_resolve_provider_spec_to_return_overridden_tier_spec() {
    let router = router();
    router.set_override("cheap", ModelTier::Standard).unwrap();
    assert_eq!(spec(&router, ModelTier::Cheap).as_deref(), Some(SONNET));
}

#[test]
fn get_override_returns_the_override() {
    let router = router();
    router.set_override("cheap", ModelTier::Standard).unwrap();
    assert_eq!(router.get_override("cheap"), Some(ModelTier::Standard));
}

#[test]
fn get_override_returns_undefined_when_no_override() {
    assert_eq!(router().get_override("analysis"), None);
}

#[test]
fn get_type_effective_tier_returns_override_when_set() {
    let router = router();
    router
        .set_override("code_review", ModelTier::Premium)
        .unwrap();
    assert_eq!(
        router.get_type_effective_tier("code_review", ModelTier::Cheap),
        ModelTier::Premium
    );
}

#[test]
fn get_type_effective_tier_returns_default_tier_when_no_override() {
    assert_eq!(
        router().get_type_effective_tier("code_review", ModelTier::Cheap),
        ModelTier::Cheap
    );
}

// describe: SQLite-persisted overrides

/// An in-memory database with the `daemon_state` table, handed to `case` inside the runtime.
fn with_db(case: impl FnOnce(Db, Handle) + 'static) {
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        let db = Db::spawn().unwrap();
        let handle = db.open(":memory:").unwrap();
        db.with(&handle, |c| {
            sb_sqlite::run(
                c,
                "CREATE TABLE IF NOT EXISTS daemon_state (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL,
                    updated_at INTEGER NOT NULL
                )",
                &[],
            )
        })
        .unwrap();
        case(db, handle);
    })
    .unwrap();
}

#[test]
fn persists_overrides_to_sqlite() {
    with_db(|db, handle| {
        let router = TierRouter::new(&tier_map(), Some((db.clone(), handle.clone()))).unwrap();
        router
            .set_override("code_review", ModelTier::Premium)
            .unwrap();

        let rows = db
            .with(&handle, |c| {
                sb_sqlite::all(
                    c,
                    "SELECT value FROM daemon_state WHERE key = ?",
                    &["delegation_tier_override:code_review".into()],
                )
            })
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows.first().unwrap().get("value"),
            Some(&Value::from("premium"))
        );
    });
}

#[test]
fn loads_overrides_from_sqlite_on_construction() {
    with_db(|db, handle| {
        db.with(&handle, |c| {
            sb_sqlite::run(
                c,
                "INSERT INTO daemon_state (key, value, updated_at) VALUES (?, ?, ?)",
                &[
                    "delegation_tier_override:analysis".into(),
                    "premium".into(),
                    sb_rt::date_now().into(),
                ],
            )
        })
        .unwrap();

        let router = TierRouter::new(&tier_map(), Some((db.clone(), handle.clone()))).unwrap();
        assert_eq!(router.get_override("analysis"), Some(ModelTier::Premium));
    });
}
