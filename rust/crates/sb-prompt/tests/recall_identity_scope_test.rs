//! `agents/automatic-recall-identity-scope.test.ts`, the per-turn context build: the memory
//! answers `retrieve` through the production filter, so a scope the caller fails to pass widens
//! the result set.
#![allow(clippy::unwrap_used, clippy::unimplemented)]

#[path = "replay_support/memory_impl.rs"]
mod memory_impl;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
use sb_contracts::memory::entry::{
    MemoryEntry, MemoryEntryBase, MemoryEntryBody, MemoryImportance, MemoryScope, NoteFields,
    NoteKind, ProjectFields,
};
use sb_contracts::memory::manager::MemoryResult;
use sb_contracts::memory::query::{RetrievalOptions, RetrievalResult};
use sb_js::json::Object;
use sb_memory::memory::retrieval_filters::{
    FilterableEntry, matches_retrieval_filters, to_retrieval_filters,
};
use sb_prompt::agents::orchestrator_context_builder as cb;
use sb_replay::TempDir;

const PROJECT: &str = "/projects/widget-shop";
const CHAT: &str = "chat-1";

const ALICE_NOTE: &str = "alice ships from the staging branch";
const BOB_NOTE: &str = "bob keeps his build under /Users/bob";
const PROJECT_NOTE: &str = "this repo builds with pnpm";
const SHARED_NOTE: &str = "the daemon restarts with pkill tsx";
const BOB_PROJECT_NOTE: &str = "bob's private note about this repo";
const OTHER_PROJECT_NOTE: &str = "the other repo builds with gradle";

struct Memory {
    entries: Vec<MemoryEntry>,
    scopes: RefCell<Vec<Option<MemoryScope>>>,
}

impl Memory {
    fn cached_analysis(
        &self,
        _project_path: &str,
    ) -> Result<MemoryResult<Option<StradaProjectAnalysis>>, AppError> {
        Ok(Ok(None))
    }

    fn retrieved(
        &self,
        options: RetrievalOptions,
    ) -> Result<MemoryResult<Vec<RetrievalResult>>, AppError> {
        self.scopes.borrow_mut().push(options.base.scope.clone());
        let filters = to_retrieval_filters(&options);
        let mut found = Vec::new();
        for entry in &self.entries {
            if matches_retrieval_filters(&FilterableEntry::from(entry), &filters, None)? {
                found.push(RetrievalResult {
                    entry: entry.clone(),
                    score: 0.9,
                    match_reason: None,
                    matched_terms: None,
                });
            }
        }
        Ok(Ok(found))
    }
}

struct Owner {
    user: Option<&'static str>,
    project: Option<&'static str>,
    chat: Option<&'static str>,
    shared: bool,
}

const UNOWNED: Owner = Owner {
    user: None,
    project: None,
    chat: Some(CHAT),
    shared: false,
};

fn entry(content: &str, body: MemoryEntryBody, owner: Owner) -> MemoryEntry {
    MemoryEntry {
        base: MemoryEntryBase {
            id: format!("mem-{}", content.get(..8).unwrap()),
            content: content.into(),
            created_at: sb_rt::date_now(),
            last_accessed_at: None,
            access_count: 0.0,
            tags: Vec::new(),
            importance: MemoryImportance::Medium,
            archived: false,
            embedding: None,
            metadata: Object::new(),
            chat_id: owner.chat.map(str::to_owned),
            user_id: owner.user.map(str::to_owned),
            project_id: owner.project.map(str::to_owned),
            shared: owner.shared.then_some(true),
            unified: None,
            read_from: Object::new(),
        },
        body,
    }
}

fn note() -> MemoryEntryBody {
    MemoryEntryBody::Note(NoteFields {
        kind: NoteKind::Note,
        title: None,
        source: "test".into(),
    })
}

fn project() -> MemoryEntryBody {
    MemoryEntryBody::Project(ProjectFields { source: None })
}

/// The two-user fixture: one private memory each, one project fact, one shared note.
fn fixture() -> Vec<MemoryEntry> {
    let of_user = |user| Owner {
        user: Some(user),
        ..UNOWNED
    };
    let of_project = |project, user| Owner {
        project: Some(project),
        user,
        chat: None,
        shared: false,
    };
    vec![
        entry(ALICE_NOTE, note(), of_user("alice")),
        entry(BOB_NOTE, note(), of_user("bob")),
        entry(PROJECT_NOTE, project(), of_project(PROJECT, None)),
        entry(
            SHARED_NOTE,
            note(),
            Owner {
                chat: None,
                shared: true,
                ..UNOWNED
            },
        ),
        // Project-typed but owned: the chat bypass project knowledge gets must not become a
        // hole in the user comparison.
        entry(
            BOB_PROJECT_NOTE,
            project(),
            of_project(PROJECT, Some("bob")),
        ),
        entry(
            OTHER_PROJECT_NOTE,
            project(),
            of_project("/projects/elsewhere", None),
        ),
    ]
}

fn memory() -> Rc<Memory> {
    Rc::new(Memory {
        entries: fixture(),
        scopes: RefCell::default(),
    })
}

/// `buildContextLayers(...).context` for `user`.
async fn context_for(memory: &Rc<Memory>, user: &str, message: &str) -> String {
    let deps = cb::ContextBuilderDeps {
        memory_manager: Some(memory.clone()),
        rag_pipeline: None,
        task_execution_store: None,
        soul_loader: None,
        dm_policy: None,
        active_goal_trees: Rc::new(RefCell::new(HashMap::new())),
        project_path: PROJECT.to_owned(),
        default_language: "en".to_owned(),
        system_prompt: "base".into(),
        task_classifier: Box::new(|_| {
            Ok(TaskClassification {
                r#type: TaskType::parse("debugging").unwrap(),
                complexity: TaskComplexity::parse("simple").unwrap(),
                criticality: TaskCriticality::parse("low").unwrap(),
            })
        }),
        tool_metadata_by_name: HashMap::new(),
        tool_definitions: Vec::new(),
        runtime_artifact_manager: None,
        trajectory_replay_retriever: None,
        get_task_execution_context: Some(Box::new(|| {
            Some(cb::TaskExecutionContext {
                chat_id: CHAT.to_owned(),
                task_run_id: None,
            })
        })),
        runtime_artifact_matches: None,
        build_worker_tool_definitions: None,
        skill_entries: None,
    };
    cb::build_context_layers(
        Rc::new(deps),
        "goal-scope".to_owned(),
        "exec-scope".to_owned(),
        message.into(),
        None,
        None,
        Some(cb::RecallIdentity {
            user_id: Some(user.to_owned()),
            project_id: Some(PROJECT.to_owned()),
        }),
    )
    .await
    .unwrap()
    .context
    .to_string_lossy()
}

fn run<F: Future<Output = ()> + 'static>(test: impl FnOnce() -> F + Send + 'static) {
    static LOG: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
    let dir = LOG.get_or_init(|| TempDir::new().unwrap());
    sb_log::create_logger("error", &dir.join("test.log")).unwrap();
    sb_rt::run(test()).unwrap();
}

#[test]
fn the_per_turn_context_build_recalls_the_current_users_memory_not_the_other_users() {
    run(|| async {
        let memory = memory();
        let for_alice = context_for(&memory, "alice", "how do we ship").await;
        assert!(for_alice.contains(ALICE_NOTE), "{for_alice}");
        assert!(!for_alice.contains(BOB_NOTE));

        let for_bob = context_for(&memory, "bob", "how do we ship").await;
        assert!(for_bob.contains(BOB_NOTE), "{for_bob}");
        assert!(!for_bob.contains(ALICE_NOTE));
    });
}

#[test]
fn the_per_turn_context_build_names_the_identity_scope_in_the_retrieve_call() {
    run(|| async {
        let memory = memory();
        context_for(&memory, "alice", "how do we ship").await;
        assert!(memory.scopes.borrow().contains(&Some(MemoryScope {
            user_id: Some("alice".to_owned()),
            chat_id: Some(CHAT.to_owned()),
            project_id: Some(PROJECT.to_owned()),
        })));
    });
}

#[test]
fn project_knowledge_and_an_explicitly_shared_note_still_reach_the_prompt() {
    run(|| async {
        let built = context_for(&memory(), "alice", "how do we build").await;
        assert!(built.contains(PROJECT_NOTE), "{built}");
        assert!(built.contains(SHARED_NOTE), "{built}");
    });
}

#[test]
fn project_knowledge_crossing_chats_is_still_not_a_way_past_the_user_or_the_project() {
    run(|| async {
        let built = context_for(&memory(), "alice", "how do we build").await;
        // Project-typed, this project — but bob's.
        assert!(!built.contains(BOB_PROJECT_NOTE), "{built}");
        // Project-typed, unowned — but another project's.
        assert!(!built.contains(OTHER_PROJECT_NOTE));
    });
}
