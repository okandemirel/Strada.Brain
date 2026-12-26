//! `automatic-recall-identity-scope.test.ts`, the refresher's cases, and the header case of
//! `src/tests/integration/mock-kimi-hook-scripts.test.ts`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::rc::Rc;

use sb_config::config::config_types::types::memory::ReRetrievalConfig;
use sb_contracts::memory::entry::{
    MemoryEntry, MemoryEntryBase, MemoryEntryBody, MemoryImportance, MemoryScope, NoteFields,
    NoteKind,
};
use sb_js::JsString;
use sb_js::json::Object;
use sb_memory::memory::retrieval_filters::FilterableEntry;
use sb_session::agents::memory_refresher::{
    MemoryRefresher, MemoryRefresherDeps, RefreshResult, RefresherIdentity,
};
use sb_session::agents::turn_context::TURN_CONTEXT_HEADER;
use support::{MemoryStub, deps, manager};

const PROJECT: &str = "/projects/widget-shop";
const CHAT: &str = "chat-1";
const ALICE_NOTE: &str = "alice ships from the staging branch";
const BOB_NOTE: &str = "bob keeps his build under /Users/bob";
const PROJECT_NOTE: &str = "this repo builds with pnpm";
const SHARED_NOTE: &str = "the daemon restarts with pkill tsx";
const BOB_PROJECT_NOTE: &str = "bob's private note about this repo";
const OTHER_PROJECT_NOTE: &str = "the other repo builds with gradle";

fn entry(content: &str, over: FilterableEntry) -> (FilterableEntry, MemoryEntry) {
    let filterable = FilterableEntry {
        entry_type: over.entry_type.clone().or(Some("note".to_owned())),
        importance: "medium".to_owned(),
        created_at: sb_rt::date_now(),
        ..over
    };
    let id = format!("mem-{}", content.chars().take(8).collect::<String>());
    let base = MemoryEntryBase {
        id,
        content: JsString::from(content),
        created_at: filterable.created_at,
        last_accessed_at: None,
        access_count: 0.0,
        tags: Vec::new(),
        importance: MemoryImportance::Medium,
        archived: false,
        embedding: None,
        metadata: Object::new(),
        chat_id: filterable.chat_id.clone(),
        user_id: filterable.user_id.clone(),
        project_id: filterable.project_id.clone(),
        shared: filterable.shared,
        unified: None,
        read_from: Object::new(),
    };
    let body = MemoryEntryBody::Note(NoteFields {
        kind: NoteKind::Note,
        title: None,
        source: JsString::from(""),
    });
    (filterable, MemoryEntry { base, body })
}

/// Two users: one private memory each, one project fact, one shared note.
fn scoped_memory() -> Rc<MemoryStub> {
    let some = |text: &str| Some(text.to_owned());
    let owned = |user: &str| FilterableEntry {
        chat_id: some(CHAT),
        user_id: some(user),
        ..FilterableEntry::default()
    };
    let project = |id: &str, user: Option<&str>| FilterableEntry {
        entry_type: some("project"),
        project_id: some(id),
        user_id: user.map(str::to_owned),
        ..FilterableEntry::default()
    };
    let shared = FilterableEntry {
        shared: Some(true),
        ..FilterableEntry::default()
    };
    Rc::new(MemoryStub {
        entries: vec![
            entry(ALICE_NOTE, owned("alice")),
            entry(BOB_NOTE, owned("bob")),
            entry(PROJECT_NOTE, project(PROJECT, None)),
            entry(SHARED_NOTE, shared),
            entry(BOB_PROJECT_NOTE, project(PROJECT, Some("bob"))),
            entry(OTHER_PROJECT_NOTE, project("/projects/elsewhere", None)),
        ],
        ..MemoryStub::default()
    })
}

fn refresh_config() -> ReRetrievalConfig {
    ReRetrievalConfig {
        enabled: true,
        interval: 5.0,
        topic_shift_enabled: true,
        topic_shift_threshold: 0.4,
        max_re_retrievals: 10.0,
        timeout_ms: 5000.0,
        memory_limit: 5.0,
        rag_top_k: 6.0,
    }
}

async fn refresh(refresher: &MemoryRefresher, query: &str) -> RefreshResult {
    refresher
        .refresh(
            JsString::from(query),
            "session-1".to_owned(),
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap()
}

fn refresher(memory: &Rc<MemoryStub>, user: Option<&str>) -> MemoryRefresher {
    MemoryRefresher::new(
        refresh_config(),
        MemoryRefresherDeps {
            chat_id: Some(CHAT.to_owned()),
            user_id: user.map(str::to_owned),
            project_id: user.map(|_| PROJECT.to_owned()),
            memory_manager: Some(memory.clone()),
            ..MemoryRefresherDeps::default()
        },
    )
}

fn context(result: &RefreshResult) -> String {
    result
        .new_memory_context
        .as_ref()
        .expect("a memory context")
        .to_string_lossy()
}

fn scope(user: Option<&str>) -> Option<MemoryScope> {
    Some(MemoryScope {
        user_id: user.map(str::to_owned),
        chat_id: Some(CHAT.to_owned()),
        project_id: user.map(|_| PROJECT.to_owned()),
    })
}

#[test]
fn the_in_run_refresher_recalls_the_current_users_memory() {
    sb_rt::run(async {
        let alice = scoped_memory();
        let for_alice =
            context(&refresh(&refresher(&alice, Some("alice")), "how do we ship").await);
        assert!(for_alice.contains(ALICE_NOTE));
        assert!(!for_alice.contains(BOB_NOTE));
        assert!(alice.scopes.borrow().contains(&scope(Some("alice"))));

        let bob = scoped_memory();
        let for_bob = context(&refresh(&refresher(&bob, Some("bob")), "how do we ship").await);
        assert!(for_bob.contains(BOB_NOTE));
        assert!(!for_bob.contains(ALICE_NOTE));
    })
    .expect("a runtime");
}

#[test]
fn the_session_manager_hands_the_runs_identity_to_its_refresher() {
    sb_rt::run(async {
        let memory = scoped_memory();
        let mut d = deps();
        d.memory_manager = Some(memory.clone());
        d.re_retrieval_config = Some(refresh_config());
        let sm = manager(d);
        let identity = RefresherIdentity {
            user_id: Some("alice".to_owned()),
            project_id: Some(PROJECT.to_owned()),
            instinct_owner: None,
        };
        let refresher = sm
            .create_memory_refresher(&[], Some(CHAT.to_owned()), Some(&identity))
            .expect("a refresher");
        let found = context(&refresh(&refresher, "how do we ship").await);
        assert!(found.contains(ALICE_NOTE));
        assert!(!found.contains(BOB_NOTE));
        assert!(memory.scopes.borrow().contains(&scope(Some("alice"))));
    })
    .expect("a runtime");
}

#[test]
fn a_refresher_with_no_identity_still_recalls_shared_memory() {
    sb_rt::run(async {
        let memory = scoped_memory();
        let found = context(&refresh(&refresher(&memory, None), "how do we restart").await);
        assert!(found.contains(SHARED_NOTE));
        assert!(memory.scopes.borrow().contains(&scope(None)));
    })
    .expect("a runtime");
}

#[test]
fn the_hook_knows_the_turn_context_header() {
    let script = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../scripts/release/mock-kimi-hook.mjs"
    ))
    .unwrap();
    let declared = script
        .split_once("export const TURN_CONTEXT_HEADER =")
        .and_then(|(_, rest)| rest.split_once('"'))
        .and_then(|(_, rest)| rest.split_once("\";"))
        .map(|(literal, _)| literal)
        .expect("the header's literal");
    assert_eq!(declared, TURN_CONTEXT_HEADER);
}
