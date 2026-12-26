//! `agents/providers/provider-manager-reset.test.ts`, `provider-preferences.test.ts` and
//! `routable-providers.test.ts`. The last sets private fields of an unconstructed manager; here
//! each manager is built with the chain, the strictness and the credentials that say the same.
#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/w3_prv4_manager.rs"]
mod manager;

use std::rc::Rc;

use common::chain::*;
use manager::*;
use sb_js::json::Value;
use sb_providers::agents::providers::provider_manager::ProviderManager;
use sb_providers::agents::providers::provider_preferences::{
    ChatProviderPreference, ProviderPreferenceStore,
};
use sb_providers::agents::providers::provider_registry::{ProviderConfig, create_provider};
use sb_replay::TempDir;
use sb_sqlite::Db;

// ── provider-manager-reset.test.ts ─────────────────────────────────────────

fn boot(setup: &Setup) -> Rc<ProviderManager> {
    let credentials = credentials(&["deepseek", "kimi"]);
    let default = create_provider(
        &ProviderConfig {
            name: "deepseek".to_owned(),
            credential: credentials[0].1.clone(),
            ..ProviderConfig::default()
        },
        &setup.deps(),
    )
    .unwrap();
    let mut spec = spec(credentials, &[], &["deepseek"]);
    spec.default_provider = default;
    spec.overrides = None;
    setup.manager(spec)
}

fn default_for(manager: &ProviderManager) -> (String, bool, bool) {
    let info = manager.get_active_info("never-seen").unwrap();
    (
        info.provider_name,
        info.is_default,
        info.selection_mode == PIN,
    )
}

#[test]
fn undoes_a_pin_for_chats_that_never_made_a_choice() {
    world(|| async {
        let setup = Setup::new();
        let manager = boot(&setup);
        manager
            .set_preference("chat-a", "kimi", None, Some(PIN))
            .unwrap();
        let pinned = default_for(&manager);
        assert_eq!((pinned.0.as_str(), pinned.2), ("kimi", true));

        manager.clear_preference("chat-a").unwrap();

        let after = default_for(&manager);
        assert_eq!((after.0.as_str(), after.1), ("deepseek", true));
    });
}

#[test]
fn stays_undone_after_a_restart_though_another_chat_still_has_its_own_choice() {
    world(|| async {
        let setup = Setup::new();
        let first = boot(&setup);
        first.set_preference("chat-b", "kimi", None, None).unwrap();
        first
            .set_preference("chat-a", "kimi", None, Some(PIN))
            .unwrap();
        first.clear_preference("chat-a").unwrap();

        let restarted = boot(&setup);

        let after = default_for(&restarted);
        assert_eq!((after.0.as_str(), after.1), ("deepseek", true));
        assert_eq!(
            restarted.get_active_info("chat-b").unwrap().provider_name,
            "kimi"
        );
        first.shutdown();
        restarted.shutdown();
    });
}

// ── provider-preferences.test.ts ───────────────────────────────────────────

fn opened(path: &str) -> ProviderPreferenceStore {
    let store = ProviderPreferenceStore::new(Db::spawn().unwrap(), path);
    store.initialize().unwrap();
    store
}

/// What the original writes with `better-sqlite3` before the store opens the file.
fn raw(path: &str, schema: &'static str, insert: &'static str, rows: Vec<Vec<Value>>) {
    let db = Db::spawn().unwrap();
    let handle = db.open(path).unwrap();
    db.with(&handle, move |c| {
        sb_sqlite::exec(c, schema)?;
        for row in &rows {
            sb_sqlite::run(c, insert, row)?;
        }
        Ok(())
    })
    .unwrap();
    db.close(&handle).unwrap();
}

#[test]
fn persists_selection_mode_together_with_provider_model() {
    world(|| async {
        let dir = TempDir::new().unwrap();
        let store = opened(&dir.join("provider-preferences.db"));
        let before = sb_rt::date_now();

        store.set("chat-1", "kimi", Some("kimi-max"), PIN).unwrap();

        let got = store.get("chat-1").unwrap().unwrap();
        assert!(got.updated_at >= before);
        assert_eq!(
            got,
            ChatProviderPreference {
                chat_id: "chat-1".to_owned(),
                provider_name: "kimi".to_owned(),
                model: Some("kimi-max".to_owned()),
                selection_mode: PIN,
                updated_at: got.updated_at,
            }
        );
        store.close();
    });
}

#[test]
fn migrates_legacy_rows_to_bias_mode_by_default() {
    world(|| async {
        let dir = TempDir::new().unwrap();
        let path = dir.join("provider-preferences.db");
        raw(
            &path,
            "CREATE TABLE provider_preferences (
              chat_id TEXT PRIMARY KEY,
              provider_name TEXT NOT NULL,
              model TEXT,
              updated_at INTEGER NOT NULL
            )",
            "INSERT INTO provider_preferences (chat_id, provider_name, model, updated_at) VALUES (?, ?, ?, ?)",
            vec![vec![
                "chat-legacy".into(),
                "openai".into(),
                "gpt-5.2".into(),
                Value::Number(123.0),
            ]],
        );

        let store = opened(&path);

        assert_eq!(
            store.get("chat-legacy").unwrap(),
            Some(ChatProviderPreference {
                chat_id: "chat-legacy".to_owned(),
                provider_name: "openai".to_owned(),
                model: Some("gpt-5.2".to_owned()),
                selection_mode: BIAS,
                updated_at: 123.0,
            })
        );
        store.close();
    });
}

#[test]
fn returns_the_most_recently_updated_preference_optionally_excluding_a_chat_id() {
    world(|| async {
        let dir = TempDir::new().unwrap();
        let path = dir.join("provider-preferences.db");
        let row = |chat: &str, provider: &str, model: &str, at: f64| -> Vec<Value> {
            vec![
                chat.into(),
                provider.into(),
                model.into(),
                "strada-preference-bias".into(),
                Value::Number(at),
            ]
        };
        raw(
            &path,
            "CREATE TABLE provider_preferences (
              chat_id TEXT PRIMARY KEY,
              provider_name TEXT NOT NULL,
              model TEXT,
              selection_mode TEXT NOT NULL DEFAULT 'strada-preference-bias',
              updated_at INTEGER NOT NULL
            )",
            "INSERT INTO provider_preferences (chat_id, provider_name, model, selection_mode, updated_at) VALUES (?, ?, ?, ?, ?)",
            vec![
                row("profile-old", "openai", "gpt-5.4", 1000.0),
                row("profile-new", "kimi", "kimi-for-coding", 2000.0),
                row(GLOBAL, "qwen", "qwen-max", 3000.0),
            ],
        );

        let store = opened(&path);

        let newest = store.get_most_recent(GLOBAL).unwrap().unwrap();
        assert_eq!(newest.chat_id, "profile-new");
        assert_eq!(newest.provider_name, "kimi");
        assert_eq!(newest.model.as_deref(), Some("kimi-for-coding"));
        // No exclusion: the port takes the id to leave out, and no chat is named "".
        assert_eq!(store.get_most_recent("").unwrap().unwrap().chat_id, GLOBAL);
        store.close();
    });
}

#[test]
fn getmostrecent_returns_undefined_when_the_store_is_empty() {
    world(|| async {
        let dir = TempDir::new().unwrap();
        let store = opened(&dir.join("provider-preferences.db"));

        assert_eq!(store.get_most_recent("").unwrap(), None);
        store.close();
    });
}

// ── routable-providers.test.ts ─────────────────────────────────────────────

fn routed(setup: &Setup, order: &[&str], strict: bool) -> Rc<ProviderManager> {
    let mut spec = spec(
        credentials(&["opencode", "opencode2", "openai"]),
        &[],
        order,
    );
    spec.strict = strict;
    setup.manager(spec)
}

/// The names in preset order, which puts `openai` first.
fn routable(order: &[&str], strict: bool) -> Vec<String> {
    let setup = Setup::new();
    routed(&setup, order, strict)
        .list_routable()
        .into_iter()
        .map(|p| p.name)
        .collect()
}

const ALL: [&str; 3] = ["openai", "opencode", "opencode2"];

#[test]
fn offers_only_the_chain_when_the_chain_is_exhaustive() {
    world(|| async {
        assert_eq!(
            routable(&["opencode", "opencode2"], true),
            ["opencode", "opencode2"]
        );
    });
}

#[test]
fn offers_everything_when_the_operator_pinned_nothing() {
    world(|| async {
        assert_eq!(routable(&[], false), ALL);
        assert_eq!(routable(&["opencode"], false), ALL);
    });
}

#[test]
fn never_returns_an_empty_pool_a_chain_nothing_matches_falls_back() {
    world(|| async {
        assert_eq!(routable(&["nothing-here"], true), ALL);
    });
}

#[test]
fn one_predicate_governs_every_door_codex_2026_09_12_p_1() {
    world(|| async {
        let setup = Setup::new();
        // A hard pin outside the chain, found by the manager in its store.
        setup
            .store()
            .set("chat-1", "openai", Some("gpt"), PIN)
            .unwrap();
        let mut spec = spec(
            credentials(&["opencode", "opencode2", "openai"]),
            &[],
            &["opencode", "opencode2"],
        );
        spec.strict = true;
        let chain = spec.default_provider.clone();
        let strict = setup.manager(spec);

        assert!(strict.allows_provider("opencode"));
        assert!(!strict.allows_provider("openai"));

        assert!(same(&strict.get_provider("chat-1").unwrap(), &chain));
        assert_eq!(
            logged("warn", "A pinned provider is outside the strict chain").len(),
            1
        );

        // A custom order is intersected with the chain.
        assert!(
            strict
                .build_resilient_provider_with_order(&names(&["openai"]), None)
                .is_none()
        );
        assert_eq!(built(), []);

        let other = Setup::new();
        assert!(routed(&other, &[], false).allows_provider("openai"));
    });
}

#[test]
fn judges_the_seat_a_name_means_not_how_the_chain_spelled_it() {
    world(|| async {
        let admits = |chain: &str, asked: &str| {
            let setup = Setup::new();
            routed(&setup, &[chain], true).allows_provider(asked)
        };
        for (chain, asked) in [
            ("anthropic", "claude"),
            ("claude", "anthropic"),
            ("anthropic", "Anthropic Claude"),
            ("moonshot", "kimi"),
            ("kimi", "Kimi (Moonshot)"),
            ("gemini", "Google Gemini"),
            ("ollama", "Ollama (Local)"),
        ] {
            assert!(admits(chain, asked), "{chain} admits {asked}");
        }
        assert!(!admits("anthropic", "openai"));
        assert!(!admits("moonshot", "claude"));
    });
}
