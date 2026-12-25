//! `memory/unified/user-profile-store.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_js::json::{self, Value};
use sb_memory::memory::unified::user_profile_store::{
    AutonomousDefaultOptions, AutonomousState, ProfileUpdates, UserProfile, UserProfileStore,
    resolve_autonomous_mode_with_default,
};
use sb_sqlite::Db;

fn open() -> UserProfileStore {
    let db = Db::spawn().unwrap();
    let handle = db.open(":memory:").unwrap();
    UserProfileStore::new(db, handle).unwrap()
}

fn upsert(store: &UserProfileStore, chat: &str, updates: ProfileUpdates) -> UserProfile {
    store.upsert_profile(chat, &updates).unwrap()
}

fn profile(store: &UserProfileStore, chat: &str) -> UserProfile {
    store.get_profile(chat).unwrap().unwrap()
}

fn s(value: &str) -> Option<String> {
    Some(value.to_owned())
}

fn named(name: &str) -> ProfileUpdates {
    ProfileUpdates {
        display_name: s(name),
        ..ProfileUpdates::default()
    }
}

fn text(value: &Value) -> String {
    json::stringify(value).unwrap()
}

fn topics(items: &[&str]) -> Vec<String> {
    items.iter().map(|i| (*i).to_owned()).collect()
}

fn preferences(store: &UserProfileStore, source: &str) -> UserProfile {
    upsert(
        store,
        "chat-9",
        ProfileUpdates {
            preferences: Some(json::parse(source).unwrap()),
            ..ProfileUpdates::default()
        },
    )
}

#[test]
fn returns_null_for_unknown_chat_id() {
    assert_eq!(open().get_profile("unknown-chat-id").unwrap(), None);
}

#[test]
fn returns_full_profile_after_upsert() {
    let store = open();
    upsert(&store, "chat-1", named("Alice"));
    let p = profile(&store, "chat-1");
    assert_eq!(p.chat_id, "chat-1");
    assert_eq!(p.display_name, s("Alice"));
    assert_eq!(
        (p.language.as_str(), p.active_persona.as_str()),
        ("en", "default")
    );
}

#[test]
fn creates_new_profile_with_defaults() {
    let p = upsert(&open(), "chat-1", ProfileUpdates::default());
    assert_eq!(p.chat_id, "chat-1");
    assert_eq!(
        (p.language.as_str(), p.active_persona.as_str()),
        ("en", "default")
    );
    assert_eq!(text(&p.preferences), "{}");
    assert_eq!(text(&p.last_topics), "[]");
    assert!(p.first_seen_at > 0.0 && p.last_seen_at > 0.0);
    assert_eq!(
        (p.display_name, p.timezone, p.context_summary),
        (None, None, None)
    );
}

#[test]
fn creates_new_profile_with_provided_values() {
    let p = upsert(
        &open(),
        "chat-2",
        ProfileUpdates {
            display_name: s("Bob"),
            language: s("tr"),
            timezone: s("Europe/Istanbul"),
            active_persona: s("casual"),
            preferences: Some(json::parse(r#"{"theme":"dark"}"#).unwrap()),
            ..ProfileUpdates::default()
        },
    );
    assert_eq!(p.chat_id, "chat-2");
    assert_eq!(p.display_name, s("Bob"));
    assert_eq!(p.language, "tr");
    assert_eq!(p.timezone, s("Europe/Istanbul"));
    assert_eq!(p.active_persona, "casual");
    assert_eq!(text(&p.preferences), r#"{"theme":"dark"}"#);
}

#[test]
fn updates_existing_profile_without_overwriting_unrelated_fields_coalesce() {
    let store = open();
    upsert(
        &store,
        "chat-3",
        ProfileUpdates {
            display_name: s("Charlie"),
            language: s("de"),
            timezone: s("Europe/Berlin"),
            active_persona: s("formal"),
            ..ProfileUpdates::default()
        },
    );
    let updated = upsert(
        &store,
        "chat-3",
        ProfileUpdates {
            language: s("fr"),
            ..ProfileUpdates::default()
        },
    );
    assert_eq!(updated.chat_id, "chat-3");
    assert_eq!(updated.language, "fr");
    assert_eq!(updated.display_name, s("Charlie"));
    assert_eq!(updated.timezone, s("Europe/Berlin"));
    assert_eq!(updated.active_persona, "formal");
}

#[test]
fn preserves_first_seen_at_on_update_but_refreshes_last_seen_at() {
    let store = open();
    let created = upsert(&store, "chat-4", named("Dave"));
    let updated = upsert(&store, "chat-4", named("David"));
    assert_eq!(updated.first_seen_at, created.first_seen_at);
    assert!(updated.last_seen_at >= created.first_seen_at);
}

#[test]
fn persists_persona_and_is_retrievable() {
    let store = open();
    upsert(&store, "chat-5", ProfileUpdates::default());
    store.set_active_persona("chat-5", "casual").unwrap();
    assert_eq!(profile(&store, "chat-5").active_persona, "casual");
}

#[test]
fn set_active_persona_auto_creates_profile_if_not_exists() {
    let store = open();
    store.set_active_persona("new-chat", "minimal").unwrap();
    let p = profile(&store, "new-chat");
    assert_eq!(
        (p.active_persona.as_str(), p.language.as_str()),
        ("minimal", "en")
    );
}

#[test]
fn stores_summary_string_and_topics_array() {
    let store = open();
    upsert(&store, "chat-6", ProfileUpdates::default());
    store
        .update_context_summary(
            "chat-6",
            "Discussed Unity shaders",
            &topics(&["shaders", "unity", "rendering"]),
        )
        .unwrap();
    let p = profile(&store, "chat-6");
    assert_eq!(p.context_summary, s("Discussed Unity shaders"));
    assert_eq!(text(&p.last_topics), r#"["shaders","unity","rendering"]"#);
}

#[test]
fn update_context_summary_auto_creates_profile_if_not_exists() {
    let store = open();
    store
        .update_context_summary("new-chat-2", "First session", &topics(&["intro"]))
        .unwrap();
    let p = profile(&store, "new-chat-2");
    assert_eq!(p.context_summary, s("First session"));
    assert_eq!(text(&p.last_topics), r#"["intro"]"#);
}

#[test]
fn overwrites_previous_summary_and_topics() {
    let store = open();
    upsert(&store, "chat-7", ProfileUpdates::default());
    store
        .update_context_summary("chat-7", "Session 1", &topics(&["topic1"]))
        .unwrap();
    store
        .update_context_summary("chat-7", "Session 2", &topics(&["topic2", "topic3"]))
        .unwrap();
    let p = profile(&store, "chat-7");
    assert_eq!(p.context_summary, s("Session 2"));
    assert_eq!(text(&p.last_topics), r#"["topic2","topic3"]"#);
}

#[test]
fn updates_last_seen_at_timestamp() {
    let store = open();
    let created = upsert(&store, "chat-8", ProfileUpdates::default());
    store.touch_last_seen("chat-8").unwrap();
    assert!(profile(&store, "chat-8").last_seen_at >= created.last_seen_at);
}

#[test]
fn touch_last_seen_auto_creates_profile_if_not_exists() {
    let store = open();
    store.touch_last_seen("new-chat-3").unwrap();
    let p = profile(&store, "new-chat-3");
    assert_eq!(
        (p.language.as_str(), p.active_persona.as_str()),
        ("en", "default")
    );
}

/// `profile.preferences.autonomousMode`
fn mode(store: &UserProfileStore, chat: &str) -> Option<Value> {
    profile(store, chat)
        .preferences
        .get("autonomousMode")
        .cloned()
}

fn resolve(store: &UserProfileStore, chat: &str, hours: f64, now: f64) -> AutonomousState {
    let (store, chat) = (store.clone(), chat.to_owned());
    let out = std::rc::Rc::new(std::cell::Cell::new(None));
    let kept = out.clone();
    sb_rt::run(async move {
        let defaults = AutonomousDefaultOptions {
            enabled: true,
            hours,
            now: Some(now),
        };
        kept.set(Some(
            resolve_autonomous_mode_with_default(&store, &chat, Some(defaults))
                .await
                .unwrap(),
        ));
    })
    .unwrap();
    out.get().unwrap()
}

fn set_mode(store: &UserProfileStore, chat: &str, enabled: bool, expires_at: Option<f64>) {
    let (store, chat) = (store.clone(), chat.to_owned());
    sb_rt::run(async move {
        store
            .set_autonomous_mode(&chat, enabled, expires_at)
            .await
            .unwrap();
    })
    .unwrap();
}

#[test]
fn hydrates_autonomous_mode_for_a_new_identity_when_defaults_are_enabled() {
    let store = open();
    let base = sb_rt::date_now() + 60_000.0;
    let result = resolve(&store, "new-auto-chat", 12.0, base);
    assert!(result.enabled);
    assert_eq!(result.expires_at, Some(base + 12.0 * 3_600_000.0));
    assert_eq!(mode(&store, "new-auto-chat"), Some(Value::Bool(true)));
}

#[test]
fn does_not_override_an_explicit_disabled_autonomy_preference() {
    let store = open();
    set_mode(&store, "chat-explicit-off", false, None);
    let result = resolve(
        &store,
        "chat-explicit-off",
        24.0,
        sb_rt::date_now() + 60_000.0,
    );
    assert_eq!(result, AutonomousState::default());
    assert_eq!(mode(&store, "chat-explicit-off"), Some(Value::Bool(false)));
}

#[test]
fn preserves_an_explicit_enabled_autonomy_preference_and_expiry() {
    let store = open();
    let expires = sb_rt::date_now() + 6.0 * 3_600_000.0;
    set_mode(&store, "chat-explicit-on", true, Some(expires));
    let result = resolve(
        &store,
        "chat-explicit-on",
        48.0,
        sb_rt::date_now() + 60_000.0,
    );
    assert!(result.enabled);
    assert_eq!(result.expires_at, Some(expires));
}

#[test]
fn should_link_and_resolve_identity_across_channels() {
    let store = open();
    store
        .link_identity("unified-user-1", "telegram", "tg_123", Some("Alice"))
        .unwrap();
    let resolve = || store.resolve_linked_identity("telegram", "tg_123").unwrap();
    assert_eq!(resolve(), None);
    let id = store.get_linked_identities("unified-user-1").unwrap()[0]
        .id
        .clone();
    store.confirm_identity_link(&id).unwrap();
    assert_eq!(resolve(), s("unified-user-1"));
}

#[test]
fn should_return_null_for_unknown_channel_identity() {
    assert_eq!(
        open()
            .resolve_linked_identity("telegram", "nonexistent_456")
            .unwrap(),
        None
    );
}

#[test]
fn should_return_all_linked_identities_for_a_unified_user() {
    let store = open();
    store
        .link_identity("unified-user-2", "telegram", "tg_200", Some("Bob"))
        .unwrap();
    store
        .link_identity("unified-user-2", "discord", "dc_200", Some("Bob#1234"))
        .unwrap();
    let links = store.get_linked_identities("unified-user-2").unwrap();
    assert_eq!(links.len(), 2);
    assert_eq!(
        (
            links[0].channel_type.as_str(),
            links[1].channel_type.as_str()
        ),
        ("telegram", "discord")
    );
    assert_eq!(links[0].display_name, s("Bob"));
    assert_eq!(links[1].display_name, s("Bob#1234"));
    assert_eq!(links[0].confirmed, 0.0);
}

#[test]
fn should_confirm_an_identity_link() {
    let store = open();
    store
        .link_identity("unified-user-3", "slack", "sl_300", None)
        .unwrap();
    let link = store
        .get_linked_identities("unified-user-3")
        .unwrap()
        .remove(0);
    assert_eq!(link.confirmed, 0.0);
    store.confirm_identity_link(&link.id).unwrap();
    assert_eq!(
        store.get_linked_identities("unified-user-3").unwrap()[0].confirmed,
        1.0
    );
}

#[test]
fn should_enforce_unique_channel_user_constraint() {
    let store = open();
    store
        .link_identity("unified-user-4", "web", "web_400", None)
        .unwrap();
    assert!(
        store
            .link_identity("unified-user-5", "web", "web_400", None)
            .is_err()
    );
}

#[test]
fn stores_and_retrieves_complex_preferences_object() {
    let store = open();
    let source = r##"{"theme":"dark","fontSize":14,"notifications":{"email":true,"push":false},"tags":["unity","c#"],"nested":{"deep":{"value":42}}}"##;
    preferences(&store, source);
    assert_eq!(text(&profile(&store, "chat-9").preferences), source);
}

#[test]
fn handles_empty_preferences_object() {
    let store = open();
    preferences(&store, "{}");
    assert_eq!(text(&profile(&store, "chat-9").preferences), "{}");
}

#[test]
fn handles_empty_topics_array() {
    let store = open();
    upsert(&store, "chat-11", ProfileUpdates::default());
    store
        .update_context_summary("chat-11", "No topics", &[])
        .unwrap();
    assert_eq!(text(&profile(&store, "chat-11").last_topics), "[]");
}
