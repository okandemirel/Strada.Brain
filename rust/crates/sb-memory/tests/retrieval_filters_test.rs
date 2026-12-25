//! `memory/retrieval-filters.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_contracts::memory::memory_interface::{
    BaseRetrievalOptions, ChatMode, MemoryEntryType, MemoryScope, RetrievalMode, RetrievalOptions,
    TextMode, TypeMode,
};
use sb_contracts::memory::unified::unified_memory_interface::{MemoryTier, UnifiedMemoryQuery};
use sb_js::json::{Object, Value};
use sb_memory::memory::retrieval_filters::{
    FilterableEntry, RetrievalFilters, UNSCOPED_CHAT_ID, has_active_filters,
    matches_retrieval_filters, matches_scope, to_retrieval_filters,
};

fn entry() -> FilterableEntry {
    FilterableEntry {
        entry_type: Some("note".to_owned()),
        importance: "medium".to_owned(),
        created_at: 1_000.0,
        chat_id: s(UNSCOPED_CHAT_ID),
        tier: s("persistent"),
        importance_score: Some(0.5),
        ..FilterableEntry::default()
    }
}

fn s(value: &str) -> Option<String> {
    Some(value.to_owned())
}

fn chat(chat_id: &str) -> FilterableEntry {
    FilterableEntry {
        chat_id: s(chat_id),
        ..entry()
    }
}

fn metadata(pairs: &[(&str, Value)]) -> Object {
    let mut out = Object::new();
    for (key, value) in pairs {
        out.insert(*key, value.clone());
    }
    out
}

fn scope(chat_id: Option<&str>, user_id: Option<&str>, project_id: Option<&str>) -> MemoryScope {
    MemoryScope {
        user_id: user_id.map(str::to_owned),
        chat_id: chat_id.map(str::to_owned),
        project_id: project_id.map(str::to_owned),
    }
}

fn in_scope(e: &FilterableEntry, c: Option<&str>, u: Option<&str>, p: Option<&str>) -> bool {
    matches_scope(e, Some(&scope(c, u, p)))
}

fn passes(e: &FilterableEntry, filters: RetrievalFilters) -> bool {
    matches_retrieval_filters(e, &filters, None).unwrap()
}

fn passes_at(e: &FilterableEntry, filters: RetrievalFilters, now: f64) -> bool {
    matches_retrieval_filters(e, &filters, Some(now)).unwrap()
}

fn scoped(c: Option<&str>, u: Option<&str>, p: Option<&str>) -> RetrievalFilters {
    RetrievalFilters {
        scope: Some(scope(c, u, p)),
        ..RetrievalFilters::default()
    }
}

macro_rules! filters {
    ($($field:ident: $value:expr),* $(,)?) => {
        RetrievalFilters { $($field: $value,)* ..RetrievalFilters::default() }
    };
}

#[test]
fn reads_chat_id_from_mode_chat_options_and_types_from_mode_type_options() {
    let chat_options = RetrievalOptions {
        base: BaseRetrievalOptions::default(),
        mode: RetrievalMode::Chat(ChatMode {
            chat_id: "A".to_owned(),
            query: None,
        }),
    };
    assert_eq!(to_retrieval_filters(&chat_options).chat_id, s("A"));
    let type_options = RetrievalOptions {
        base: BaseRetrievalOptions {
            types: Some(vec![
                MemoryEntryType::from("note"),
                MemoryEntryType::from("task"),
            ]),
            ..BaseRetrievalOptions::default()
        },
        mode: RetrievalMode::Type(TypeMode { query: None }),
    };
    assert_eq!(
        to_retrieval_filters(&type_options).types,
        Some(vec!["note".to_owned(), "task".to_owned()])
    );
}

#[test]
fn reads_the_flat_unified_memory_query_fields_chat_id_type_tier_domain_min_importance_scope() {
    let query = UnifiedMemoryQuery {
        base: BaseRetrievalOptions {
            scope: Some(scope(None, Some("u1"), None)),
            ..BaseRetrievalOptions::default()
        },
        chat_id: s("A"),
        r#type: Some(MemoryEntryType::from("task")),
        tier: Some(MemoryTier::from("working")),
        domain: s("d"),
        min_importance: Some(0.4),
        ..UnifiedMemoryQuery::default()
    };
    let f = to_retrieval_filters(&query);
    assert_eq!(
        (
            f.chat_id.as_deref(),
            f.entry_type.as_deref(),
            f.tier.as_deref()
        ),
        (Some("A"), Some("task"), Some("working"))
    );
    assert_eq!(
        (f.domain.as_deref(), f.min_importance),
        (Some("d"), Some(0.4))
    );
    assert_eq!(f.scope, Some(scope(None, Some("u1"), None)));
    assert!(has_active_filters(&f));
    let text = RetrievalOptions {
        base: BaseRetrievalOptions::default(),
        mode: RetrievalMode::Text(TextMode {
            query: "q".into(),
            use_tf_idf: None,
        }),
    };
    assert!(!has_active_filters(&to_retrieval_filters(&text)));
}

#[test]
fn applies_chat_id_type_tier_domain_exactly_as_the_vector_path_did() {
    let e = FilterableEntry {
        chat_id: s("A"),
        entry_type: s("task"),
        tier: s("working"),
        domain: s("unity"),
        ..entry()
    };
    assert!(passes(&e, filters! { chat_id: s("A") }));
    assert!(!passes(&e, filters! { chat_id: s("B") }));
    assert!(passes(&e, filters! { entry_type: s("task") }));
    assert!(!passes(&e, filters! { entry_type: s("note") }));
    assert!(passes(
        &e,
        filters! { types: Some(vec!["note".into(), "task".into()]) }
    ));
    assert!(!passes(&e, filters! { types: Some(vec!["note".into()]) }));
    assert!(passes(&e, filters! { tier: s("working") }));
    assert!(!passes(&e, filters! { tier: s("persistent") }));
    assert!(passes(&e, filters! { domain: s("unity") }));
    assert!(!passes(&e, filters! { domain: s("web") }));
}

#[test]
fn applies_min_importance_expiry_tags_importance_archived_and_time_range() {
    let e = FilterableEntry {
        tags: vec!["a".into(), "b".into()],
        importance: "high".to_owned(),
        created_at: 500.0,
        expires_at: Some(900.0),
        ..entry()
    };
    assert!(passes_at(&e, filters! { min_importance: Some(0.5) }, 100.0));
    assert!(!passes_at(
        &e,
        filters! { min_importance: Some(0.9) },
        100.0
    ));
    assert!(!passes_at(&e, filters! {}, 1_000.0));
    assert!(passes_at(
        &e,
        filters! { include_expired: Some(true) },
        1_000.0
    ));
    assert!(passes_at(
        &e,
        filters! { tags: Some(vec!["a".into()]) },
        100.0
    ));
    assert!(!passes_at(
        &e,
        filters! { tags: Some(vec!["a".into(), "z".into()]) },
        100.0
    ));
    assert!(passes_at(
        &e,
        filters! { importance: Some(vec!["high".into()]) },
        100.0
    ));
    assert!(!passes_at(
        &e,
        filters! { importance: Some(vec!["low".into()]) },
        100.0
    ));
    let archived = FilterableEntry {
        archived: true,
        ..entry()
    };
    assert!(!passes(
        &archived,
        filters! { include_archived: Some(false) }
    ));
    assert!(passes(&archived, filters! {}));
    assert!(!passes_at(&e, filters! { after: Some(600.0) }, 100.0));
    assert!(!passes_at(&e, filters! { before: Some(400.0) }, 100.0));
    assert!(passes_at(
        &e,
        filters! { after: Some(400.0), before: Some(600.0) },
        100.0
    ));
}

#[test]
fn excludes_entries_carrying_a_different_chat_id_user_id_project_id() {
    let a = FilterableEntry {
        user_id: s("u1"),
        project_id: s("p1"),
        ..chat("A")
    };
    assert!(in_scope(&a, Some("A"), None, None));
    assert!(!in_scope(&a, Some("B"), None, None));
    assert!(in_scope(&a, None, Some("u1"), None));
    assert!(!in_scope(&a, None, Some("u2"), None));
    assert!(in_scope(&a, None, None, Some("p1")));
    assert!(!in_scope(&a, None, None, Some("p2")));
}

#[test]
fn keeps_entries_with_no_user_id_project_id_and_reads_identity_from_metadata() {
    assert!(in_scope(&chat("A"), Some("A"), Some("u1"), Some("p1")));
    let via_meta = FilterableEntry {
        metadata: metadata(&[("userId", "u2".into())]),
        ..entry()
    };
    assert!(!in_scope(&via_meta, None, Some("u1"), None));
    assert!(in_scope(&via_meta, None, Some("u2"), None));
}

#[test]
fn no_scope_keeps_todays_behaviour() {
    let e = FilterableEntry {
        user_id: s("u9"),
        ..chat("A")
    };
    assert!(matches_scope(&e, None));
}

fn missing() -> FilterableEntry {
    FilterableEntry {
        chat_id: None,
        ..entry()
    }
}

#[test]
fn an_entry_with_chat_id_default_or_missing_is_not_returned_to_a_scoped_chat() {
    let unowned = chat(UNSCOPED_CHAT_ID);
    assert!(!in_scope(&unowned, Some("A"), None, None));
    assert!(!in_scope(&missing(), Some("A"), None, None));
    assert!(!passes(&unowned, scoped(Some("A"), None, None)));
}

#[test]
fn it_is_returned_when_no_scope_is_given_when_the_scope_names_no_chat_or_when_the_scopes_chat_id_is_default()
 {
    let unowned = chat(UNSCOPED_CHAT_ID);
    assert!(matches_scope(&unowned, None));
    assert!(in_scope(&unowned, None, Some("u1"), None));
    assert!(in_scope(&unowned, Some(UNSCOPED_CHAT_ID), None, None));
    assert!(in_scope(&missing(), Some(UNSCOPED_CHAT_ID), None, None));
}

#[test]
fn an_explicitly_shared_entry_shared_true_or_metadata_shared_crosses_chats() {
    let shared = |e: FilterableEntry| FilterableEntry {
        shared: Some(true),
        ..e
    };
    assert!(in_scope(
        &shared(chat(UNSCOPED_CHAT_ID)),
        Some("A"),
        None,
        None
    ));
    let via_meta = FilterableEntry {
        metadata: metadata(&[("shared", Value::Bool(true))]),
        ..missing()
    };
    assert!(in_scope(&via_meta, Some("A"), None, None));
    assert!(in_scope(&shared(chat("B")), Some("A"), None, None));
    let text_marker = FilterableEntry {
        metadata: metadata(&[("shared", "yes".into())]),
        ..chat(UNSCOPED_CHAT_ID)
    };
    assert!(!in_scope(&text_marker, Some("A"), None, None));
}

#[test]
fn an_owned_entry_still_matches_its_own_chat_and_no_other() {
    assert!(in_scope(&chat("A"), Some("A"), None, None));
    assert!(!in_scope(&chat("A"), Some("B"), None, None));
}

fn project() -> FilterableEntry {
    FilterableEntry {
        entry_type: s("project"),
        project_id: s("p1"),
        ..entry()
    }
}

#[test]
fn is_excluded_from_an_unfiltered_or_personally_scoped_retrieval() {
    assert!(!passes(&project(), filters! {}));
    assert!(!passes(&project(), scoped(Some("A"), Some("u1"), None)));
}

#[test]
fn is_returned_when_asked_for_by_type_or_when_the_scope_names_its_project() {
    assert!(passes(&project(), filters! { entry_type: s("project") }));
    assert!(passes(
        &project(),
        filters! { types: Some(vec!["project".into()]) }
    ));
    assert!(passes(&project(), scoped(None, None, Some("p1"))));
    assert!(!passes(&project(), scoped(None, None, Some("p2"))));
}

fn alice_project_a() -> FilterableEntry {
    FilterableEntry {
        user_id: s("alice"),
        project_id: s("project-A"),
        shared: Some(true),
        ..chat("A")
    }
}

#[test]
fn a_shared_note_with_a_different_user_id_is_excluded_from_that_users_scope() {
    let e = alice_project_a();
    assert!(!in_scope(&e, None, Some("bob"), None));
    assert!(!in_scope(&e, Some("B"), Some("bob"), None));
    assert!(!passes(&e, scoped(Some("B"), Some("bob"), None)));
}

#[test]
fn a_shared_note_with_a_different_project_id_is_excluded_from_that_projects_scope() {
    let e = alice_project_a();
    assert!(!in_scope(&e, None, None, Some("project-B")));
    assert!(!passes(&e, scoped(Some("B"), None, Some("project-B"))));
    let via_meta = FilterableEntry {
        shared: Some(true),
        metadata: metadata(&[("userId", "alice".into()), ("shared", Value::Bool(true))]),
        ..chat("A")
    };
    assert!(!in_scope(&via_meta, Some("B"), Some("bob"), None));
}

#[test]
fn the_share_still_bypasses_the_chat_comparison_for_the_same_user_and_project() {
    let e = alice_project_a();
    assert!(in_scope(&e, Some("B"), Some("alice"), Some("project-A")));
    assert!(in_scope(&e, Some("B"), None, None));
    let nobody = FilterableEntry {
        shared: Some(true),
        ..chat("A")
    };
    assert!(in_scope(&nobody, Some("B"), Some("bob"), None));
}

fn alice_conversation() -> FilterableEntry {
    FilterableEntry {
        entry_type: s("conversation"),
        user_id: s("alice"),
        ..chat("web-conn-1")
    }
}

#[test]
fn is_returned_to_the_same_person_in_another_chat() {
    let e = alice_conversation();
    assert!(in_scope(&e, Some("web-conn-2"), Some("alice"), None));
    assert!(passes(&e, scoped(Some("web-conn-2"), Some("alice"), None)));
    let via_meta = FilterableEntry {
        metadata: metadata(&[("userId", "alice".into())]),
        ..chat("web-conn-1")
    };
    assert!(in_scope(&via_meta, Some("web-conn-2"), Some("alice"), None));
}

#[test]
fn is_never_returned_to_another_person_in_its_own_chat_or_any_other() {
    let e = alice_conversation();
    assert!(!in_scope(&e, Some("web-conn-3"), Some("bob"), None));
    assert!(!in_scope(&e, Some("web-conn-1"), Some("bob"), None));
}

#[test]
fn a_scope_that_names_no_person_still_falls_back_to_the_chat() {
    let e = alice_conversation();
    assert!(!in_scope(&e, Some("web-conn-2"), None, None));
    assert!(in_scope(&e, Some("web-conn-1"), None, None));
}

#[test]
fn a_memory_that_names_no_person_stays_its_chats_whoever_asks() {
    let chat_only = FilterableEntry {
        entry_type: s("conversation"),
        ..chat("group-1")
    };
    assert!(!in_scope(
        &chat_only,
        Some("web-conn-2"),
        Some("alice"),
        None
    ));
    assert!(in_scope(&chat_only, Some("group-1"), Some("alice"), None));
}

#[test]
fn the_project_comparison_still_applies_to_the_persons_own_memory() {
    let e = FilterableEntry {
        user_id: s("alice"),
        project_id: s("project-A"),
        ..chat("web-conn-1")
    };
    assert!(in_scope(
        &e,
        Some("web-conn-2"),
        Some("alice"),
        Some("project-A")
    ));
    assert!(!in_scope(
        &e,
        Some("web-conn-2"),
        Some("alice"),
        Some("project-B")
    ));
}
