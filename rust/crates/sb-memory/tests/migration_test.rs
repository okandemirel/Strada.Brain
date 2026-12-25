//! The cases of `src/memory/unified/migration.test.ts`.

#![allow(clippy::unwrap_used, clippy::string_slice)]

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use sb_contracts::memory::unified::unified_memory_interface::{MemoryTier, NewUnifiedEntry};
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::{self, Value};
use sb_memory::memory::unified::agentdb_memory::AgentDbMemory;
use sb_memory::memory::unified::agentdb_sqlite::EntryRef;
use sb_memory::memory::unified::migration::{
    MIGRATION_MARKER, MemoryMigrator, MigrationConfig, MigrationTarget, TierAssignment,
    run_automatic_migration,
};
use sb_sqlite::Db;

mod agentdb_memory_common;
use agentdb_memory_common::{TempDir, run, standard};

const DAY: f64 = 24.0 * 60.0 * 60.0 * 1000.0;

struct World {
    temp: TempDir,
    memory: AgentDbMemory,
}

async fn world() -> World {
    let temp = TempDir::new();
    let mut config = standard(&temp.join("agentdb"));
    config.ephemeral_ttl_ms = DAY;
    let memory = AgentDbMemory::new(config, Db::spawn().unwrap());
    memory.initialize().await.unwrap();
    World { temp, memory }
}

impl World {
    fn path(&self) -> String {
        self.temp.path()
    }

    fn write(&self, name: &str, content: &str) {
        std::fs::write(self.temp.join(name), content).unwrap();
    }

    fn marked(&self) -> bool {
        Path::new(&self.temp.join(MIGRATION_MARKER)).exists()
    }

    fn config(&self, tier: TierAssignment, target: Rc<dyn MigrationTarget>) -> MigrationConfig {
        MigrationConfig {
            source_path: self.path(),
            target_memory: target,
            tier_assignment: tier,
            max_entries: None,
        }
    }

    fn migrator(&self, tier: TierAssignment) -> MemoryMigrator {
        MemoryMigrator::new(self.config(tier, Rc::new(self.memory.clone())))
    }

    async fn auto(&self) -> Option<f64> {
        run_automatic_migration(&self.path(), Rc::new(self.memory.clone()))
            .await
            .unwrap()
            .map(|status| status.entries_migrated)
    }

    async fn tier(&self, tier: MemoryTier) -> Vec<EntryRef> {
        self.memory.get_by_tier(tier, None).await
    }

    async fn stored(&self) -> Vec<EntryRef> {
        let mut all = Vec::new();
        for tier in [
            MemoryTier::Working,
            MemoryTier::Ephemeral,
            MemoryTier::Persistent,
        ] {
            all.extend(self.tier(tier).await);
        }
        all
    }

    async fn stored_contents(&self) -> Vec<String> {
        let mut contents: Vec<String> = self
            .stored()
            .await
            .iter()
            .map(|e| e.borrow().base.content.to_string_lossy())
            .collect();
        contents.sort();
        contents
    }
}

fn iso(at: f64) -> String {
    sb_js::date::to_iso_string(at).unwrap()
}

fn now_iso() -> String {
    iso(sb_rt::date_now())
}

/// A `memory.json` of these entries, each the members of an object.
fn legacy(entries: &[String]) -> String {
    format!(
        r#"{{"version":1,"entries":[{}],"index":{{"df":{{}},"docCount":{}}}}}"#,
        entries
            .iter()
            .map(|e| format!("{{{e}}}"))
            .collect::<Vec<_>>()
            .join(","),
        entries.len()
    )
}

fn note(id: &str, content: &str, created_at: &str) -> String {
    format!(
        r#""id":"{id}","type":"note","content":"{content}","createdAt":"{created_at}","tags":[]"#
    )
}

/// `createLegacyData(count)`.
fn counted(count: usize) -> String {
    let entries: Vec<String> = (0..count)
        .map(|i| {
            note(
                &format!("entry-{i}"),
                &format!("Test content for entry number {i} with some searchable words"),
                &iso(sb_rt::date_now() - i as f64 * 60_000.0),
            )
        })
        .collect();
    legacy(&entries)
}

/// The two entries the "migration process" block starts from.
fn process(world: &World) {
    let conversation = format!(
        r#""id":"conv-1","type":"conversation","chatId":"chat-1","content":"Test conversation about machine learning","createdAt":"{}","tags":["ai","ml"]"#,
        now_iso()
    );
    let note = note(
        "note-1",
        "Important note about project architecture",
        &iso(sb_rt::date_now() - 10.0 * DAY),
    );
    world.write("memory.json", &legacy(&[conversation, note]));
}

#[test]
fn detects_when_migration_is_needed() {
    run(async {
        let w = world().await;
        w.write(
            "memory.json",
            &legacy(&[note("test-1", "Test", &now_iso())]),
        );
        assert!(MemoryMigrator::is_migration_needed(&w.path()).unwrap());
    });
}

#[test]
fn detects_when_migration_is_not_needed() {
    run(async {
        let w = world().await;
        assert!(!MemoryMigrator::is_migration_needed(&w.path()).unwrap());
    });
}

#[test]
fn provides_a_migration_preview() {
    run(async {
        let w = world().await;
        let entries = [
            note("test-1", "Note 1", &now_iso()),
            note("test-2", "Note 2", &now_iso()),
        ];
        w.write("memory.json", &legacy(&entries));
        let preview = MemoryMigrator::get_migration_preview(&w.path());
        assert!(preview.can_migrate);
        assert_eq!(preview.entry_count, Value::Number(2.0));
        assert!(preview.estimated_size_bytes > 0.0);
    });
}

#[test]
fn migrates_entries_successfully() {
    run(async {
        let w = world().await;
        process(&w);
        let status = w.migrator(TierAssignment::Age).migrate().await;
        assert!(status.is_complete);
        assert_eq!(status.entries_migrated, 2.0);
        assert_eq!(status.entries_failed, 0.0);
    });
}

#[test]
fn assigns_tiers_based_on_age() {
    run(async {
        let w = world().await;
        process(&w);
        w.migrator(TierAssignment::Age).migrate().await;
        let persistent = w.tier(MemoryTier::Persistent).await;
        assert!(!persistent.is_empty());
        let content = persistent[0].borrow().base.content.to_string_lossy();
        assert!(content.contains("architecture"));
    });
}

#[test]
fn creates_a_backup() {
    run(async {
        let w = world().await;
        process(&w);
        let backup = w.temp.join("backup");
        w.migrator(TierAssignment::Age)
            .create_backup(&backup)
            .unwrap();
        assert!(Path::new(&format!("{backup}/memory-backup.json")).exists());
    });
}

#[test]
fn never_puts_a_migrated_entry_on_the_ephemeral_ttl() {
    run(async {
        let w = world().await;
        let old = note(
            "three-days",
            "a note written three days ago",
            &iso(sb_rt::date_now() - 3.0 * DAY),
        );
        w.write("memory.json", &legacy(&[old]));
        w.auto().await;
        let stored = w.stored().await;
        let entry = stored[0].borrow();
        assert_eq!(entry.state.tier, MemoryTier::Persistent);
        assert_eq!(entry.state.expires_at, None);
    });
}

#[test]
fn carries_archived_importance_time_and_ownership_over() {
    run(async {
        let w = world().await;
        let created_at = sb_rt::date_now() - 20.0 * DAY;
        let owned = format!(
            r#"{},"chatId":"chat-9","userId":"u1","projectId":"p1","shared":true,"archived":true,"importance":"critical""#,
            note(
                "owned",
                "an archived critical shared note",
                &iso(created_at)
            )
        );
        w.write("memory.json", &legacy(&[owned]));
        w.auto().await;
        let stored = w.stored().await;
        let base = &stored[0].borrow().base;
        assert!(base.archived);
        assert_eq!(base.importance.as_str(), "critical");
        assert_eq!(base.created_at, created_at);
        assert_eq!(base.chat_id.as_deref(), Some("chat-9"));
        assert_eq!(base.user_id.as_deref(), Some("u1"));
        assert_eq!(base.project_id.as_deref(), Some("p1"));
        assert_eq!(base.shared, Some(true));
    });
}

#[test]
fn imports_what_the_file_store_wrote_after_a_clean_migration_and_only_that() {
    run(async {
        let w = world().await;
        let first = note(
            "before",
            "written before the migration",
            &iso(sb_rt::date_now() - 2.0 * DAY),
        );
        w.write("memory.json", &legacy(std::slice::from_ref(&first)));
        w.auto().await;
        assert!(!MemoryMigrator::is_migration_needed(&w.path()).unwrap());

        let later = note("after", "written by the file backend later", &now_iso());
        w.write("memory.json", &legacy(&[first, later]));
        assert!(MemoryMigrator::is_migration_needed(&w.path()).unwrap());
        w.auto().await;
        assert_eq!(
            w.stored_contents().await,
            [
                "written before the migration",
                "written by the file backend later"
            ]
        );
        assert!(!MemoryMigrator::is_migration_needed(&w.path()).unwrap());
    });
}

#[test]
fn reads_a_marker_without_ids_as_covering_what_existed_then() {
    run(async {
        let w = world().await;
        let marked_at = sb_rt::date_now() - DAY;
        w.write(
            MIGRATION_MARKER,
            &format!(
                r#"{{"completedAt":"{}","entriesMigrated":1,"entriesFailed":0,"sourceSystem":"file-memory-tfidf","version":2}}"#,
                iso(marked_at)
            ),
        );
        let entries = [
            note("old", "imported by the earlier run", &iso(marked_at - DAY)),
            note("new", "written after the earlier run", &now_iso()),
        ];
        w.write("memory.json", &legacy(&entries));
        assert!(MemoryMigrator::is_migration_needed(&w.path()).unwrap());
        w.auto().await;
        assert_eq!(w.stored_contents().await, ["written after the earlier run"]);
    });
}

#[test]
fn skips_when_no_legacy_memory_exists() {
    run(async {
        let w = world().await;
        assert_eq!(w.auto().await, None);
    });
}

#[test]
fn runs_migration_when_legacy_memory_exists() {
    run(async {
        let w = world().await;
        w.write(
            "memory.json",
            &legacy(&[note("test-1", "Test", &now_iso())]),
        );
        let status = run_automatic_migration(&w.path(), Rc::new(w.memory.clone()))
            .await
            .unwrap();
        assert!(status.unwrap().is_complete);
    });
}

#[test]
fn writes_a_marker_file_after_a_successful_migration() {
    run(async {
        let w = world().await;
        w.write("memory.json", &counted(3));
        w.migrator(TierAssignment::Age).migrate().await;
        let marker = std::fs::read_to_string(w.temp.join(MIGRATION_MARKER)).unwrap();
        let marker = json::parse(&marker).unwrap();
        assert!(marker.get("completedAt").is_some());
        assert_eq!(marker.get("entriesMigrated"), Some(&Value::Number(3.0)));
        assert_eq!(marker.get("entriesFailed"), Some(&Value::Number(0.0)));
        assert_eq!(
            marker.get("sourceSystem"),
            Some(&Value::from("file-memory-tfidf"))
        );
        assert_eq!(marker.get("version"), Some(&Value::Number(2.0)));
    });
}

#[test]
fn needs_no_migration_when_the_marker_exists() {
    run(async {
        let w = world().await;
        w.write("memory.json", &counted(1));
        w.write(
            MIGRATION_MARKER,
            &format!(
                r#"{{"completedAt":"{}","entriesMigrated":1,"entriesFailed":0,"sourceSystem":"file-memory-tfidf","version":2}}"#,
                now_iso()
            ),
        );
        assert!(!MemoryMigrator::is_migration_needed(&w.path()).unwrap());
    });
}

#[test]
fn does_not_duplicate_entries_when_run_twice() {
    run(async {
        let w = world().await;
        w.write("memory.json", &counted(2));
        assert_eq!(w.auto().await, Some(2.0));
        assert_eq!(w.auto().await, None);
    });
}

#[test]
fn counts_every_source_entry_as_migrated_or_failed() {
    run(async {
        let w = world().await;
        w.write("memory.json", &counted(5));
        let status = w.migrator(TierAssignment::Age).migrate().await;
        assert_eq!(status.entries_migrated + status.entries_failed, 5.0);
    });
}

#[test]
fn logs_each_failed_entry_with_its_id() {
    run(async {
        let w = world().await;
        let entries = [
            note("ok-1", "Valid entry", &now_iso()),
            note("ok-2", "Another valid entry", &now_iso()),
        ];
        w.write("memory.json", &legacy(&entries));
        let status = w.migrator(TierAssignment::Age).migrate().await;
        assert_eq!(status.entries_migrated + status.entries_failed, 2.0);
        for error in &status.errors {
            assert!(error.to_string_lossy().to_lowercase().contains("entry"));
        }
    });
}

#[test]
fn caps_migration_at_max_entries() {
    run(async {
        let w = world().await;
        w.write("memory.json", &counted(10));
        let mut config = w.config(TierAssignment::Age, Rc::new(w.memory.clone()));
        config.max_entries = Some(5.0);
        let status = MemoryMigrator::new(config).migrate().await;
        assert!(status.entries_migrated + status.entries_failed <= 5.0);
        assert!(status.entries_migrated <= 5.0);
    });
}

/// Fails one entry once, with an error result.
struct FailOnce {
    memory: AgentDbMemory,
    failing: &'static str,
    fail: Cell<bool>,
    stored: RefCell<Vec<NewUnifiedEntry>>,
}

impl MigrationTarget for FailOnce {
    fn store_entry(
        &self,
        entry: NewUnifiedEntry,
    ) -> LocalFuture<'static, Result<Result<(), AppError>, AppError>> {
        if entry.entry.content.to_string_lossy() == self.failing && self.fail.get() {
            let error = AppError::new("embedding provider down");
            return Box::pin(std::future::ready(Ok(Err(error))));
        }
        self.stored.borrow_mut().push(entry.clone());
        MigrationTarget::store_entry(&self.memory, entry)
    }
}

#[test]
fn counts_an_err_result_as_failed_and_retries_only_what_failed() {
    run(async {
        let w = world().await;
        w.write("memory.json", &counted(3));
        let failing = "Test content for entry number 1 with some searchable words";
        let target = Rc::new(FailOnce {
            memory: w.memory.clone(),
            failing,
            fail: Cell::new(true),
            stored: RefCell::default(),
        });
        let migrate = || MemoryMigrator::new(w.config(TierAssignment::Age, target.clone()));

        let first = migrate().migrate().await;
        assert_eq!(first.entries_failed, 1.0);
        assert_eq!(first.entries_migrated, 2.0);
        assert!(!w.marked());
        assert_eq!(target.stored.borrow().len(), 2);
        for new in target.stored.borrow().iter() {
            assert!(new.state.importance_score.is_finite());
            assert!(!new.entry.archived);
            assert!(new.entry.metadata.is_empty());
        }

        target.fail.set(false);
        let second = migrate().migrate().await;
        assert_eq!(second.entries_failed, 0.0);
        assert_eq!(target.stored.borrow().len(), 3);
        let last = target.stored.borrow()[2].entry.content.to_string_lossy();
        assert_eq!(last, failing);
        assert!(w.marked());
    });
}
