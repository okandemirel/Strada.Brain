//! The cases of `src/memory/file-memory-manager.test.ts`. The original fills the store with
//! `storeNote` in many of them; here conversations are stored, and notes (which nothing stores
//! any more) stand in `memory.json` as the original wrote them.

#![allow(clippy::unwrap_used, clippy::string_slice)]

use std::path::Path;

use sb_contracts::intelligence::strada_analyzer::*;
use sb_contracts::memory::memory_interface::*;
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_memory::memory::file_memory_manager::FileMemoryManager;

mod agentdb_memory_common;
use agentdb_memory_common::{TempDir, run};

async fn open(dir: &str, max: Option<f64>) -> FileMemoryManager {
    let manager = FileMemoryManager::new(dir, max);
    manager.initialize().await.unwrap().unwrap();
    manager
}

async fn close(manager: &FileMemoryManager) {
    manager.shutdown().await.unwrap().unwrap();
}

async fn say(manager: &FileMemoryManager, chat: &str, text: &str) -> String {
    tell(manager, chat, text, StoreConversationOptions::default()).await
}

async fn tell(
    manager: &FileMemoryManager,
    chat: &str,
    text: &str,
    options: StoreConversationOptions,
) -> String {
    manager
        .store_conversation(chat, &text.into(), Some(options))
        .await
        .unwrap()
        .unwrap()
}

fn by_text(query: &str, limit: Option<f64>, min_score: Option<f64>) -> RetrievalOptions {
    RetrievalOptions {
        base: BaseRetrievalOptions {
            limit,
            min_score,
            ..BaseRetrievalOptions::default()
        },
        mode: RetrievalMode::Text(TextMode {
            query: query.into(),
            use_tf_idf: None,
        }),
    }
}

async fn found(manager: &FileMemoryManager, options: RetrievalOptions) -> Vec<RetrievalResult> {
    manager.retrieve(options).await.unwrap().unwrap()
}

fn contents(results: &[RetrievalResult]) -> Vec<String> {
    results
        .iter()
        .map(|r| r.entry.base.content.to_string_lossy())
        .collect()
}

fn ids(results: &[RetrievalResult]) -> Vec<String> {
    results.iter().map(|r| r.entry.base.id.clone()).collect()
}

/// Writes a `memory.json` of notes: `(id, content, further members)`.
fn plant_notes(dir: &str, notes: &[(&str, &str, &str)]) {
    let entries: Vec<String> = notes
        .iter()
        .map(|(id, content, more)| {
            format!(
                r#"{{"id":"{id}","type":"note","content":"{content}","createdAt":"2020-01-01T00:00:00.000Z","tags":[]{more}}}"#
            )
        })
        .collect();
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        format!("{dir}/memory.json"),
        format!(
            r#"{{"version":1,"entries":[{}],"index":{{"df":{{}},"docCount":0}}}}"#,
            entries.join(",")
        ),
    )
    .unwrap();
}

fn analysis(analyzed_at: f64) -> StradaProjectAnalysis {
    StradaProjectAnalysis {
        modules: vec![ModuleInfo {
            name: "Combat".into(),
            class_name: "CombatModuleConfig".into(),
            file_path: "Assets/Modules/Combat/CombatModuleConfig.cs".into(),
            namespace: "Game.Combat".into(),
            systems: vec!["DamageSystem".into()],
            services: vec!["ICombatService".into()],
            dependencies: Vec::new(),
            line_number: 5.0,
        }],
        systems: vec![SystemInfo {
            name: "DamageSystem".into(),
            file_path: "Assets/Modules/Combat/Systems/DamageSystem.cs".into(),
            namespace: "Game.Combat".into(),
            base_class: "SystemBase".into(),
            line_number: 8.0,
        }],
        components: Vec::new(),
        services: Vec::new(),
        mediators: Vec::new(),
        controllers: Vec::new(),
        events: Vec::new(),
        dependencies: Vec::new(),
        asmdefs: Vec::new(),
        prefabs: Vec::new(),
        scenes: Vec::new(),
        cs_file_count: 10.0,
        analyzed_file_count: 10.0,
        skipped_files: Vec::new(),
        analyzed_at,
    }
}

async fn cache(manager: &FileMemoryManager, analyzed_at: f64, path: &str) {
    manager
        .cache_analysis(analysis(analyzed_at), path, None)
        .await
        .unwrap()
        .unwrap();
}

async fn cached(
    manager: &FileMemoryManager,
    path: &str,
    max_age: Option<f64>,
) -> Option<StradaProjectAnalysis> {
    manager
        .get_cached_analysis(path, max_age)
        .await
        .unwrap()
        .unwrap()
}

#[test]
fn creates_the_db_directory_on_initialize() {
    run(async {
        let temp = TempDir::new();
        let dir = temp.join("memory-db");
        close(&open(&dir, None).await).await;
        assert!(Path::new(&dir).is_dir());
    });
}

#[test]
fn starts_with_empty_state() {
    run(async {
        let temp = TempDir::new();
        let manager = open(&temp.join("db"), None).await;
        let stats = manager.get_stats().unwrap();
        assert_eq!(stats.total_entries, 0.0);
        assert_eq!(stats.conversation_count, 0.0);
        assert_eq!(stats.note_count, 0.0);
        assert!(!stats.has_analysis_cache);
        close(&manager).await;
    });
}

#[test]
fn persists_and_restores_entries_across_restarts() {
    run(async {
        let temp = TempDir::new();
        let dir = temp.join("db");
        plant_notes(
            &dir,
            &[("n1", "Important: use SystemBase for ECS systems", "")],
        );
        let first = open(&dir, None).await;
        say(&first, "chat1", "Discussed combat system design").await;
        close(&first).await;

        let second = open(&dir, None).await;
        let stats = second.get_stats().unwrap();
        assert_eq!(stats.total_entries, 2.0);
        assert_eq!(stats.conversation_count, 1.0);
        assert_eq!(stats.note_count, 1.0);
        close(&second).await;
    });
}

fn in_chat(chat: &str, query: &str, limit: Option<f64>) -> RetrievalOptions {
    RetrievalOptions {
        base: BaseRetrievalOptions {
            limit,
            min_score: Some(0.0),
            ..BaseRetrievalOptions::default()
        },
        mode: RetrievalMode::Chat(ChatMode {
            chat_id: chat.to_owned(),
            query: Some(query.into()),
        }),
    }
}

#[test]
fn stores_and_retrieves_conversation_entries() {
    run(async {
        let temp = TempDir::new();
        let manager = open(&temp.join("db"), None).await;
        say(&manager, "chat1", "Created combat module with DamageSystem").await;
        say(
            &manager,
            "chat1",
            "Added Health component with MaxHealth field",
        )
        .await;
        say(&manager, "chat2", "Discussed inventory system design").await;
        let history = found(&manager, in_chat("chat1", "combat module health", None)).await;
        assert_eq!(history.len(), 2);
        assert!(
            contents(&history)
                .iter()
                .any(|c| c.contains("combat module"))
        );
        close(&manager).await;
    });
}

#[test]
fn limits_chat_results() {
    run(async {
        let temp = TempDir::new();
        let manager = open(&temp.join("db"), None).await;
        for i in 0..5 {
            say(&manager, "chat1", &format!("Message {i}")).await;
        }
        let limited = found(&manager, in_chat("chat1", "message", Some(2.0))).await;
        // All five score the same, so the first two stored are kept.
        assert_eq!(contents(&limited), ["Message 0", "Message 1"]);
        close(&manager).await;
    });
}

#[test]
fn stores_entries_with_tags() {
    run(async {
        let temp = TempDir::new();
        let manager = open(&temp.join("db"), None).await;
        let options = StoreConversationOptions {
            tags: Some(vec!["architecture".into(), "ecs".into()]),
            ..StoreConversationOptions::default()
        };
        tell(
            &manager,
            "c1",
            "Use EntityMediator for ECS-View bridge",
            options,
        )
        .await;
        assert_eq!(manager.get_stats().unwrap().conversation_count, 1.0);
        let hits = found(&manager, by_text("EntityMediator bridge", None, None)).await;
        assert_eq!(
            hits[0].entry.base.tags,
            vec![JsString::from("architecture"), JsString::from("ecs")]
        );
        close(&manager).await;
    });
}

#[test]
fn finds_relevant_entries_by_query() {
    run(async {
        let temp = TempDir::new();
        let manager = open(&temp.join("db"), None).await;
        say(
            &manager,
            "c1",
            "Created DamageSystem using SystemBase for combat calculations",
        )
        .await;
        say(
            &manager,
            "c1",
            "Added Health component with MaxHealth and CurrentHealth fields",
        )
        .await;
        say(
            &manager,
            "c1",
            "Inventory system uses ItemData ScriptableObjects",
        )
        .await;
        let results = found(&manager, by_text("damage system combat", None, None)).await;
        assert!(!results.is_empty());
        assert!(contents(&results)[0].contains("DamageSystem"));
        assert!(results[0].score > 0.0);
        close(&manager).await;
    });
}

#[test]
fn filters_by_type() {
    run(async {
        let temp = TempDir::new();
        let dir = temp.join("db");
        plant_notes(&dir, &[("n1", "Combat architecture note", "")]);
        let manager = open(&dir, None).await;
        say(&manager, "c1", "Combat module discussion").await;
        let options = RetrievalOptions {
            base: BaseRetrievalOptions {
                types: Some(vec![MemoryEntryType::Note]),
                ..BaseRetrievalOptions::default()
            },
            mode: RetrievalMode::Type(TypeMode {
                query: Some("combat".into()),
            }),
        };
        // A type-mode query has no terms to rank by, so nothing is returned.
        let results = found(&manager, options.clone()).await;
        assert!(
            results
                .iter()
                .all(|r| r.entry.body.entry_type() == Some(MemoryEntryType::Note))
        );
        let by_query = RetrievalOptions {
            mode: by_text("combat", None, None).mode,
            ..options
        };
        assert_eq!(ids(&found(&manager, by_query).await), ["n1"]);
        close(&manager).await;
    });
}

#[test]
fn filters_by_chat_id() {
    run(async {
        let temp = TempDir::new();
        let manager = open(&temp.join("db"), None).await;
        say(&manager, "chat-a", "Combat design chat A").await;
        say(&manager, "chat-b", "Combat design chat B").await;
        let results = found(&manager, in_chat("chat-a", "combat design", None)).await;
        assert!(results.iter().all(|r| {
            r.entry.body.entry_type() == Some(MemoryEntryType::Conversation)
                && r.entry.base.chat_id.as_deref() == Some("chat-a")
        }));
        close(&manager).await;
    });
}

#[test]
fn respects_limit() {
    run(async {
        let temp = TempDir::new();
        let manager = open(&temp.join("db"), None).await;
        for i in 0..10 {
            say(
                &manager,
                "c1",
                &format!("Combat note variant {i} with system and component"),
            )
            .await;
        }
        let results = found(
            &manager,
            by_text("combat system component", Some(3.0), None),
        )
        .await;
        assert!(results.len() <= 3);
        close(&manager).await;
    });
}

#[test]
fn returns_empty_for_an_unrelated_query() {
    run(async {
        let temp = TempDir::new();
        let manager = open(&temp.join("db"), None).await;
        say(&manager, "c1", "Combat system with DamageDealer component").await;
        let results = found(
            &manager,
            by_text("inventory crafting recipe", None, Some(0.3)),
        )
        .await;
        assert!(results.is_empty());
        close(&manager).await;
    });
}

#[test]
fn returns_empty_for_an_empty_query() {
    run(async {
        let temp = TempDir::new();
        let manager = open(&temp.join("db"), None).await;
        say(&manager, "c1", "Something").await;
        assert!(found(&manager, by_text("", None, None)).await.is_empty());
        close(&manager).await;
    });
}

/// Every result with its score.
async fn scored(manager: &FileMemoryManager, query: &str) -> Vec<(String, f64)> {
    let results = found(manager, by_text(query, Some(100.0), Some(0.0))).await;
    contents(&results)
        .into_iter()
        .zip(results.iter().map(|r| r.score))
        .collect()
}

fn close_to(a: &[(String, f64)], b: &[(String, f64)]) {
    assert_eq!(a.len(), b.len());
    for (content, score) in b {
        let other = a.iter().find(|(c, _)| c == content).unwrap().1;
        assert!((other - score).abs() < 5e-11, "{content}: {other} {score}");
    }
}

#[test]
fn invalidates_cached_entry_vectors_when_the_corpus_grows() {
    run(async {
        let docs = [
            "DamageSystem applies combat damage to Health components",
            "Inventory system stores ItemData ScriptableObjects",
            "PathfindingSystem computes navigation for combat units",
        ];
        let extra = "Combat tuning notes for the damage system pipeline";
        let temp = TempDir::new();
        let incremental = open(&temp.join("inc"), None).await;
        for doc in docs {
            say(&incremental, "c", doc).await;
        }
        scored(&incremental, "combat damage system").await;
        say(&incremental, "c", extra).await;
        let warmed = scored(&incremental, "combat damage system").await;
        close(&incremental).await;

        let fresh = open(&temp.join("fresh"), None).await;
        for doc in docs.iter().chain([&extra]) {
            say(&fresh, "c", doc).await;
        }
        close_to(&warmed, &scored(&fresh, "combat damage system").await);
        close(&fresh).await;
    });
}

/// Eviction is what still takes a document out of the corpus.
#[test]
fn invalidates_cached_entry_vectors_when_an_entry_is_removed() {
    run(async {
        let a = "DamageSystem applies combat damage to units";
        let b = "Inventory system stores ItemData ScriptableObjects";
        let c = "Pathfinding navigation for combat squads";
        let temp = TempDir::new();
        let incremental = open(&temp.join("inc"), Some(2.0)).await;
        say(&incremental, "c", a).await;
        let low = StoreConversationOptions {
            importance: Some(MemoryImportance::Low),
            ..StoreConversationOptions::default()
        };
        tell(&incremental, "c", b, low).await;
        scored(&incremental, "combat damage").await;
        say(&incremental, "c", c).await;
        let warmed = scored(&incremental, "combat damage").await;
        close(&incremental).await;

        let fresh = open(&temp.join("fresh"), None).await;
        say(&fresh, "c", a).await;
        say(&fresh, "c", c).await;
        close_to(&warmed, &scored(&fresh, "combat damage").await);
        close(&fresh).await;
    });
}

#[test]
fn returns_identical_results_on_repeated_queries_without_corpus_change() {
    run(async {
        let temp = TempDir::new();
        let manager = open(&temp.join("db"), None).await;
        say(
            &manager,
            "c",
            "DamageSystem combat note with Health component",
        )
        .await;
        say(&manager, "c", "Inventory ItemData ScriptableObject note").await;
        let first = scored(&manager, "combat damage").await;
        assert_eq!(scored(&manager, "combat damage").await, first);
        close(&manager).await;
    });
}

#[test]
fn caches_and_retrieves_analysis() {
    run(async {
        let temp = TempDir::new();
        let manager = open(&temp.join("db"), None).await;
        cache(&manager, sb_rt::date_now(), "/test/project").await;
        let got = cached(&manager, "/test/project", None).await.unwrap();
        assert_eq!(got.modules.len(), 1);
        assert_eq!(got.modules[0].name, "Combat");
        assert_eq!(got.systems.len(), 1);
        assert_eq!(got.cs_file_count, 10.0);
        close(&manager).await;
    });
}

#[test]
fn returns_none_for_a_different_project_path() {
    run(async {
        let temp = TempDir::new();
        let manager = open(&temp.join("db"), None).await;
        cache(&manager, sb_rt::date_now(), "/project-a").await;
        assert!(cached(&manager, "/project-b", None).await.is_none());
        close(&manager).await;
    });
}

#[test]
fn returns_none_when_the_cache_is_expired() {
    run(async {
        let temp = TempDir::new();
        let manager = open(&temp.join("db"), None).await;
        cache(&manager, sb_rt::date_now() - 2.0 * 3_600_000.0, "/test").await;
        assert!(cached(&manager, "/test", Some(3_600_000.0)).await.is_none());
        close(&manager).await;
    });
}

#[test]
fn persists_the_analysis_cache_to_disk() {
    run(async {
        let temp = TempDir::new();
        let dir = temp.join("db");
        let manager = open(&dir, None).await;
        cache(&manager, sb_rt::date_now(), "/test").await;
        close(&manager).await;
        let raw = std::fs::read_to_string(format!("{dir}/analysis.json")).unwrap();
        let data = json::parse(&raw).unwrap();
        assert_eq!(data.get("projectPath"), Some(&Value::from("/test")));
        let modules = data.get("analysis").unwrap().get("modules").unwrap();
        assert_eq!(modules.as_array().unwrap().len(), 1);
    });
}

#[test]
fn restores_the_analysis_cache_across_restarts() {
    run(async {
        let temp = TempDir::new();
        let dir = temp.join("db");
        let first = open(&dir, None).await;
        cache(&first, sb_rt::date_now(), "/test").await;
        close(&first).await;
        let second = open(&dir, None).await;
        assert!(second.get_stats().unwrap().has_analysis_cache);
        let got = cached(&second, "/test", None).await.unwrap();
        assert_eq!(got.modules[0].name, "Combat");
        close(&second).await;
    });
}

#[test]
fn evicts_the_oldest_entries_when_exceeding_capacity() {
    run(async {
        let temp = TempDir::new();
        sb_rt::use_virtual_time();
        let manager = open(&temp.join("db"), Some(5.0)).await;
        for i in 0..8 {
            say(&manager, "c", &format!("Entry {i}")).await;
            sb_rt::sleep(10.0).await;
        }
        assert_eq!(manager.get_stats().unwrap().total_entries, 5.0);
        let kept = contents(&found(&manager, by_text("entry", Some(10.0), Some(0.0))).await);
        for gone in ["Entry 0", "Entry 1", "Entry 2"] {
            assert!(!kept.iter().any(|c| c == gone), "{kept:?}");
        }
        close(&manager).await;
    });
}

#[test]
fn keeps_a_high_importance_entry_over_older_low_importance_ones() {
    run(async {
        let temp = TempDir::new();
        let manager = open(&temp.join("db"), Some(2.0)).await;
        let importance = |i: MemoryImportance| StoreConversationOptions {
            importance: Some(i),
            ..StoreConversationOptions::default()
        };
        let critical = importance(MemoryImportance::Critical);
        tell(&manager, "c", "keep this critical note", critical).await;
        tell(
            &manager,
            "c",
            "drop one low note",
            importance(MemoryImportance::Low),
        )
        .await;
        tell(
            &manager,
            "c",
            "drop two low note",
            importance(MemoryImportance::Low),
        )
        .await;
        assert_eq!(manager.get_stats().unwrap().total_entries, 2.0);
        let options = by_text("keep drop critical low note", Some(10.0), Some(0.0));
        let kept = contents(&found(&manager, options).await);
        assert!(kept.iter().any(|c| c == "keep this critical note"));
        close(&manager).await;
    });
}

#[test]
fn evicts_an_archived_entry_before_a_live_one() {
    run(async {
        let temp = TempDir::new();
        let dir = temp.join("db");
        plant_notes(
            &dir,
            &[
                ("a", "alpha live oldest note", ""),
                ("b", "beta note", r#","archived":true"#),
            ],
        );
        let manager = open(&dir, Some(2.0)).await;
        say(&manager, "c", "gamma note").await;
        let options = by_text("alpha beta gamma note", Some(10.0), Some(0.0));
        let kept = contents(&found(&manager, options).await);
        assert!(kept.iter().any(|c| c == "alpha live oldest note"));
        assert!(!kept.iter().any(|c| c == "beta note"));
        close(&manager).await;
    });
}

#[test]
fn retrieve_is_consistent_and_reflects_newly_stored_content() {
    run(async {
        let temp = TempDir::new();
        let manager = open(&temp.join("db"), None).await;
        say(&manager, "c", "alpha combat system note").await;
        let first = scored(&manager, "combat system").await;
        assert_eq!(scored(&manager, "combat system").await, first);
        say(&manager, "c", "beta combat system note").await;
        let third = scored(&manager, "combat system").await;
        assert!(third.iter().any(|(c, _)| c == "beta combat system note"));
        close(&manager).await;
    });
}

fn scoped(query: &str, chat: Option<&str>, user: Option<&str>) -> RetrievalOptions {
    let mut options = by_text(query, None, None);
    options.base.scope = Some(MemoryScope {
        chat_id: chat.map(str::to_owned),
        user_id: user.map(str::to_owned),
        project_id: None,
    });
    options
}

#[test]
fn a_note_of_one_chat_is_recalled_in_its_scope_only_and_survives_a_reload() {
    run(async {
        let temp = TempDir::new();
        let dir = temp.join("db");
        plant_notes(
            &dir,
            &[
                (
                    "owned",
                    "combat damage system note for chat A",
                    r#","chatId":"A","userId":"alice""#,
                ),
                (
                    "unknown",
                    "combat damage system note of unknown ownership",
                    "",
                ),
            ],
        );
        let manager = open(&dir, None).await;
        let query = "combat damage system";
        assert_eq!(
            ids(&found(&manager, scoped(query, Some("A"), None)).await),
            ["owned"]
        );
        assert!(
            found(&manager, scoped(query, Some("B"), None))
                .await
                .is_empty()
        );
        let bob = ids(&found(&manager, scoped(query, None, Some("bob"))).await);
        assert!(!bob.contains(&"owned".to_owned()));
        // A stored conversation makes the store save, the note with it.
        say(&manager, "elsewhere", "unrelated harbour crane").await;
        close(&manager).await;

        let reopened = open(&dir, None).await;
        let again = found(&reopened, scoped(query, Some("A"), None)).await;
        assert_eq!(ids(&again), ["owned"]);
        assert_eq!(again[0].entry.base.user_id.as_deref(), Some("alice"));
        close(&reopened).await;
    });
}

#[test]
fn a_shared_note_is_recalled_by_every_chat_and_the_flag_survives_a_reload() {
    run(async {
        let temp = TempDir::new();
        let dir = temp.join("db");
        plant_notes(
            &dir,
            &[(
                "shared",
                "shared inventory ScriptableObject note",
                r#","shared":true"#,
            )],
        );
        let manager = open(&dir, None).await;
        say(&manager, "elsewhere", "unrelated harbour crane").await;
        close(&manager).await;
        let reopened = open(&dir, None).await;
        let options = scoped("inventory ScriptableObject", Some("any-chat"), None);
        assert_eq!(ids(&found(&reopened, options).await), ["shared"]);
        close(&reopened).await;
    });
}

#[test]
fn a_conversation_with_a_user_is_recalled_by_that_person_from_another_chat_only() {
    run(async {
        let temp = TempDir::new();
        let dir = temp.join("db");
        let manager = open(&dir, None).await;
        let alice = StoreConversationOptions {
            user_id: Some("alice".into()),
            ..StoreConversationOptions::default()
        };
        let owned = tell(
            &manager,
            "web-conn-1",
            "harbour level tide timer crane puzzle",
            alice,
        )
        .await;
        say(
            &manager,
            "web-conn-1",
            "harbour level tide timer of a chat with no known person",
        )
        .await;
        close(&manager).await;

        let reopened = open(&dir, None).await;
        let query = "harbour tide timer crane";
        let found_by_alice =
            found(&reopened, scoped(query, Some("web-conn-2"), Some("alice"))).await;
        assert_eq!(ids(&found_by_alice), [owned]);
        assert_eq!(
            found_by_alice[0].entry.base.user_id.as_deref(),
            Some("alice")
        );
        let bob = found(&reopened, scoped(query, Some("web-conn-3"), Some("bob"))).await;
        assert!(bob.is_empty());
        close(&reopened).await;
    });
}

fn aside(dir: &str) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with("memory.json.corrupt-"))
        .collect()
}

#[test]
fn moves_an_unparseable_memory_json_aside() {
    run(async {
        let temp = TempDir::new();
        let dir = temp.join("db");
        let first = open(&dir, None).await;
        say(&first, "c", "the only copy of a precious memory").await;
        close(&first).await;
        let original = std::fs::read_to_string(format!("{dir}/memory.json")).unwrap();
        let bytes = original.as_bytes();
        let truncated = &bytes[..bytes.len() / 2];
        std::fs::write(format!("{dir}/memory.json"), truncated).unwrap();

        let second = open(&dir, None).await;
        say(&second, "c", "new note").await;
        close(&second).await;
        let names = aside(&dir);
        assert_eq!(names.len(), 1);
        let kept = std::fs::read(format!("{dir}/{}", names[0])).unwrap();
        assert_eq!(kept, truncated);
        let saved = std::fs::read_to_string(format!("{dir}/memory.json")).unwrap();
        let saved = json::parse(&saved).unwrap();
        assert_eq!(saved.get("entries").unwrap().as_array().unwrap().len(), 1);
    });
}

#[test]
fn moves_a_memory_json_of_an_unknown_format_aside_too() {
    run(async {
        let temp = TempDir::new();
        let dir = temp.join("db");
        std::fs::create_dir_all(&dir).unwrap();
        let future = r#"{"version":2,"records":[{"id":"x"}]}"#;
        std::fs::write(format!("{dir}/memory.json"), future).unwrap();
        let manager = open(&dir, None).await;
        say(&manager, "c", "new note").await;
        close(&manager).await;
        let names = aside(&dir);
        assert_eq!(names.len(), 1);
        let kept = std::fs::read_to_string(format!("{dir}/{}", names[0])).unwrap();
        assert_eq!(kept, future);
    });
}

#[test]
fn serializes_overlapping_saves_and_leaves_no_temp_files_behind() {
    run(async {
        let temp = TempDir::new();
        let dir = temp.join("db");
        let manager = open(&dir, None).await;
        for i in 0..20 {
            say(
                &manager,
                "c",
                &format!("note number {i} about combat systems"),
            )
            .await;
        }
        // Two shutdowns at once both save.
        let (a, b) = (manager.clone(), manager.clone());
        let first = sb_rt::start(async move { a.shutdown().await });
        let second = sb_rt::start(async move { b.shutdown().await });
        first.await.unwrap().unwrap();
        second.await.unwrap().unwrap();
        let temporary = std::fs::read_dir(&dir)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".tmp")
            })
            .count();
        assert_eq!(temporary, 0);
        let saved = std::fs::read_to_string(format!("{dir}/memory.json")).unwrap();
        let saved = json::parse(&saved).unwrap();
        assert_eq!(saved.get("entries").unwrap().as_array().unwrap().len(), 20);
    });
}
