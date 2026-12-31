//! `learning/storage/cross-session.test.ts`: cross-session learning transfer. The one case that
//! calls `metrics-cli.ts` is ported in sb-app (W10-CLI1).

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use sb_config::config::config::{reset_config_cache, validate_config};
use sb_config::config::config_types::Config;
use sb_contracts::core::event_bus::{LearningEvent, typed_event_bus};
use sb_contracts::learning::types::{
    DEFAULT_LEARNING_CONFIG, Instinct, InstinctAgeExpiredEvent, InstinctMergedEvent,
    InstinctScopeEvent, InstinctStats, LearningConfig, PatternMatch, ScopeFilterMode,
};
use sb_contracts::types::index::ValidationResult;
use sb_js::json::{Object, Value};
use sb_learning::agents::instinct_retriever::*;
use sb_learning::learning::matching::pattern_matcher::*;
use sb_learning::learning::pipeline::learning_pipeline::{LearningPipeline, NewInstinct};
use sb_learning::learning::storage::learning_storage::*;
use sb_learning::learning::storage::migrations::cross_session_provenance_001::migration_001_cross_session_provenance;
use sb_learning::learning::storage::migrations::{Migration, MigrationRunner};
use sb_records::metrics::metrics_recorder::MetricsRecorder;
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_replay::TempDir;
use sb_rt::{BusListener, Emit, Handled};
use sb_sqlite::{Db, Handle};

const DAY: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
const ALPHA: &str = "/projects/alpha";

/// The timestamp of the emitted events.
const SENT: f64 = 2_000_000_000_000.0;

fn run(case: impl AsyncFnOnce() + 'static) {
    sb_rt::run(async move { case().await }).unwrap();
}

/// `Date.now()`: the clock runs, as in the original.
fn now() -> f64 {
    sb_rt::date_now()
}

// ─── Config ──────────────────────────────────────────────────────────────────

/// `validateConfig` of the two required members and `extra`.
fn validated(extra: &[(&str, &str)]) -> Config {
    reset_config_cache();
    let project = TempDir::new().unwrap();
    let mut raw = Object::new();
    let key = [
        "sk-",
        "test-key-000000000000000000000000000000000000000000000000",
    ]
    .concat();
    raw.insert("anthropicApiKey", Value::from(key.as_str()));
    raw.insert("unityProjectPath", Value::from(project.path()));
    for (name, value) in extra {
        raw.insert(*name, Value::from(*value));
    }
    match validate_config(&Value::Object(raw)).unwrap() {
        ValidationResult::Valid { value } => value,
        ValidationResult::Invalid { errors } => panic!("invalid: {errors:?}"),
    }
}

#[test]
fn should_parse_defaults_correctly() {
    let cross = validated(&[]).cross_session;
    assert!(cross.enabled);
    assert_eq!(cross.max_age_days, 90.0);
    assert_eq!(cross.scope_filter, ScopeFilterMode::ProjectAndUniversal);
    assert_eq!(cross.recency_boost, 1.0);
    assert_eq!(cross.scope_boost, 1.1);
    assert_eq!(cross.promotion_threshold, 3.0);
}

#[test]
fn should_accept_max_age_days_override() {
    let config = validated(&[("crossSessionMaxAgeDays", "60")]);
    assert_eq!(config.cross_session.max_age_days, 60.0);
}

#[test]
fn should_accept_scope_filter_values() {
    for (text, filter) in [
        ("project-only", ScopeFilterMode::ProjectOnly),
        ("project+universal", ScopeFilterMode::ProjectAndUniversal),
        ("all", ScopeFilterMode::All),
    ] {
        let config = validated(&[("crossSessionScopeFilter", text)]);
        assert_eq!(config.cross_session.scope_filter, filter);
    }
}

// ─── Types and events ────────────────────────────────────────────────────────

fn stats(suggested: f64, applied: f64, failed: f64, rate: f64, ms: f64) -> InstinctStats {
    InstinctStats {
        times_suggested: suggested,
        times_applied: applied,
        times_failed: failed,
        success_rate: rate,
        average_execution_ms: ms,
        ..Default::default()
    }
}

/// `makeInstinct`.
fn make(id: &str) -> Instinct {
    Instinct {
        id: id.into(),
        name: "Test instinct".into(),
        r#type: "error_fix".into(),
        status: "active".into(),
        confidence: 0.8,
        trigger_pattern: "test pattern".into(),
        action: r#"{"description":"test action"}"#.into(),
        context_conditions: Vec::new(),
        stats: stats(0.0, 0.0, 0.0, 0.0, 0.0),
        created_at: now(),
        updated_at: now(),
        evolved_to: None,
        source_trajectory_ids: Vec::new(),
        tags: Vec::new(),
        embedding: None,
        bayesian_alpha: None,
        bayesian_beta: None,
        cooling_started_at: None,
        cooling_failures: None,
        origin_session_id: None,
        origin_boot_count: None,
        cross_session_hit_count: None,
        migrated_at: None,
        factor_recency: None,
        factor_consistency: None,
        factor_scope_breadth: None,
        factor_user_validation: None,
        factor_cross_session: None,
        trust_level: None,
        seed: None,
        scope_type: None,
        user_id: None,
    }
}

fn triggered(id: &str, trigger: &str) -> Instinct {
    let mut held = make(id);
    held.trigger_pattern = trigger.into();
    held
}

/// An instinct with a trigger, an advice and stats.
fn advising(id: &str, trigger: &str, advice: &str, stats: InstinctStats) -> Instinct {
    let mut held = triggered(id, trigger);
    held.action = format!(r#"{{"description":"{advice}"}}"#).into();
    held.stats = stats;
    held
}

fn aged(id: &str, days: f64) -> Instinct {
    let mut held = make(id);
    held.created_at = now() - days * DAY;
    held.updated_at = held.created_at;
    held
}

#[test]
fn should_include_the_provenance_fields() {
    let mut instinct = make("instinct_test_001");
    instinct.origin_session_id = Some("session_abc".into());
    instinct.origin_boot_count = Some(5.0);
    instinct.cross_session_hit_count = Some(3.0);
    instinct.migrated_at = Some(SENT);

    assert_eq!(instinct.origin_session_id, Some("session_abc".into()));
    assert_eq!(instinct.origin_boot_count, Some(5.0));
    assert_eq!(instinct.cross_session_hit_count, Some(3.0));
    assert!(instinct.migrated_at.is_some());
}

#[test]
fn should_include_the_scope_promoted_merged_and_age_expired_events() {
    run(async || {
        let bus = typed_event_bus::<LearningEvent>();
        let heard: Rc<RefCell<Vec<&'static str>>> = Rc::default();
        let sink = heard.clone();
        let listener: BusListener<LearningEvent> = Rc::new(move |event| {
            // Each payload is taken apart member by member.
            match event {
                LearningEvent::InstinctScopePromoted(e) => {
                    let InstinctScopeEvent {
                        instinct,
                        project_path,
                        promoted_to_universal,
                        distinct_project_count,
                        timestamp,
                    } = &**e;
                    assert_eq!(instinct.id.as_str(), "instinct_test");
                    assert_eq!(project_path, "/test/project");
                    assert!(*promoted_to_universal);
                    assert_eq!(*distinct_project_count, 3.0);
                    assert_eq!(*timestamp, SENT);
                    sink.borrow_mut().push("scope_promoted");
                }
                LearningEvent::InstinctMerged(e) => {
                    let InstinctMergedEvent {
                        winner,
                        loser_id,
                        reason,
                        timestamp,
                    } = &**e;
                    assert_eq!(winner.id.as_str(), "instinct_winner");
                    assert_eq!(loser_id.as_str(), "instinct_loser");
                    assert_eq!(reason.to_string_lossy(), "duplicate pattern");
                    assert_eq!(*timestamp, SENT);
                    sink.borrow_mut().push("merged");
                }
                LearningEvent::InstinctAgeExpired(e) => {
                    let InstinctAgeExpiredEvent {
                        instinct_id,
                        age_days,
                        max_age_days,
                        timestamp,
                    } = e;
                    assert_eq!(instinct_id.as_str(), "instinct_old");
                    assert_eq!(*age_days, 100.0);
                    assert_eq!(*max_age_days, 90.0);
                    assert_eq!(*timestamp, SENT);
                    sink.borrow_mut().push("age_expired");
                }
                _ => panic!("another event"),
            }
            Handled::Done(Ok(()))
        });
        for name in [
            "instinct:scope_promoted",
            "instinct:merged",
            "instinct:age_expired",
        ] {
            bus.on(name, &listener);
        }

        bus.emit(&LearningEvent::InstinctScopePromoted(Box::new(
            InstinctScopeEvent {
                instinct: make("instinct_test"),
                project_path: "/test/project".into(),
                promoted_to_universal: true,
                distinct_project_count: 3.0,
                timestamp: SENT,
            },
        )));
        bus.emit(&LearningEvent::InstinctMerged(Box::new(
            InstinctMergedEvent {
                winner: make("instinct_winner"),
                loser_id: "instinct_loser".into(),
                reason: "duplicate pattern".into(),
                timestamp: SENT,
            },
        )));
        bus.emit(&LearningEvent::InstinctAgeExpired(
            InstinctAgeExpiredEvent {
                instinct_id: "instinct_old".into(),
                age_days: 100.0,
                max_age_days: 90.0,
                timestamp: SENT,
            },
        ));
        bus.shutdown().await;

        assert_eq!(*heard.borrow(), ["scope_promoted", "merged", "age_expired"]);
    });
}

// ─── Migrations ──────────────────────────────────────────────────────────────

/// The instincts table before the provenance columns.
const BASE_SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS instincts (
      id TEXT PRIMARY KEY,
      name TEXT NOT NULL,
      type TEXT NOT NULL CHECK(type IN ('error_fix', 'tool_usage', 'correction', 'verification', 'optimization', 'tool_chain')),
      status TEXT NOT NULL DEFAULT 'proposed' CHECK(status IN ('proposed', 'active', 'deprecated', 'evolved', 'permanent')),
      confidence REAL NOT NULL DEFAULT 0.0 CHECK(confidence >= 0.0 AND confidence <= 1.0),
      trigger_pattern TEXT NOT NULL,
      action TEXT NOT NULL,
      context_conditions TEXT NOT NULL,
      stats TEXT NOT NULL,
      embedding TEXT,
      created_at INTEGER NOT NULL,
      updated_at INTEGER NOT NULL,
      evolved_to TEXT,
      bayesian_alpha REAL DEFAULT 1.0,
      bayesian_beta REAL DEFAULT 1.0,
      cooling_started_at INTEGER,
      cooling_failures INTEGER DEFAULT 0
    );
    CREATE INDEX IF NOT EXISTS idx_instincts_status_confidence ON instincts(status, confidence DESC);
    CREATE INDEX IF NOT EXISTS idx_instincts_type_status ON instincts(type, status);
";

#[derive(Clone)]
struct Base {
    db: Db,
    handle: Handle,
}

impl Base {
    fn new() -> Base {
        let db = Db::spawn().unwrap();
        let handle = db.open(":memory:").unwrap();
        let base = Base { db, handle };
        base.exec(BASE_SCHEMA);
        base
    }

    fn exec(&self, sql: &str) {
        let sql = sql.to_owned();
        self.db
            .with(&self.handle, move |c| sb_sqlite::exec(c, &sql))
            .unwrap();
    }

    fn all(&self, sql: &str) -> Vec<Object> {
        let sql = sql.to_owned();
        self.db
            .with(&self.handle, move |c| sb_sqlite::all(c, &sql, &[]))
            .unwrap()
    }

    fn runner(&self) -> MigrationRunner {
        MigrationRunner::new(self.db.clone(), self.handle.clone(), ":memory:")
    }

    fn insert(&self, id: &str, created_at: u32) {
        self.exec(&format!(
            "INSERT INTO instincts (id, name, type, status, confidence, trigger_pattern, action, context_conditions, stats, created_at, updated_at)
             VALUES ('{id}', 'Test {id}', 'error_fix', 'active', 0.8, 'test pattern', 'test action', '[]', '{{}}', {created_at}, {created_at})"
        ));
    }

    fn close(self) {
        self.db.close(&self.handle).unwrap();
    }
}

fn migration(name: &str, up: impl FnOnce() + Send + 'static) -> Migration {
    Migration {
        name: name.to_owned(),
        up: Box::new(move |_, _| {
            up();
            Ok(())
        }),
    }
}

#[test]
fn should_create_migrations_table_if_not_exists() {
    run(async || {
        let base = Base::new();
        base.runner().run(Vec::new()).unwrap();
        let rows =
            base.all("SELECT name FROM sqlite_master WHERE type='table' AND name='migrations'");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].get("name"), Some(&Value::from("migrations")));
        base.close();
    });
}

#[test]
fn should_skip_already_applied_migrations() {
    run(async || {
        let base = Base::new();
        let runner = base.runner();
        let calls = Arc::new(AtomicUsize::new(0));
        let test_migration = || {
            let calls = calls.clone();
            Migration {
                name: "test-migration".to_owned(),
                up: Box::new(move |c, _| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    sb_sqlite::exec(
                        c,
                        "CREATE TABLE IF NOT EXISTS test_table (id TEXT PRIMARY KEY)",
                    )
                }),
            }
        };

        let first = runner.run(vec![test_migration()]).unwrap();
        assert_eq!(first.applied, ["test-migration"]);
        assert!(first.skipped.is_empty());
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let second = runner.run(vec![test_migration()]).unwrap();
        assert!(second.applied.is_empty());
        assert_eq!(second.skipped, ["test-migration"]);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        base.close();
    });
}

#[test]
fn should_apply_new_migrations_in_order() {
    run(async || {
        let base = Base::new();
        let order: Arc<Mutex<Vec<&str>>> = Arc::default();
        let migrations = [
            ("001-first", "first"),
            ("002-second", "second"),
            ("003-third", "third"),
        ]
        .map(|(name, word)| {
            let order = order.clone();
            migration(name, move || order.lock().unwrap().push(word))
        });
        let result = base.runner().run(migrations.into()).unwrap();
        assert_eq!(result.applied, ["001-first", "002-second", "003-third"]);
        assert_eq!(*order.lock().unwrap(), ["first", "second", "third"]);
        base.close();
    });
}

#[test]
fn should_auto_backup_when_unapplied_migrations_exist() {
    run(async || {
        // A `:memory:` database has no backup; the run does not fail.
        let base = Base::new();
        let result = base.runner().run(vec![migration("test", || {})]).unwrap();
        assert_eq!(result.applied, ["test"]);
        base.close();
    });
}

fn migrate(base: &Base) {
    base.runner()
        .run(vec![migration_001_cross_session_provenance()])
        .unwrap();
}

#[test]
fn should_add_provenance_columns_to_instincts() {
    run(async || {
        let base = Base::new();
        migrate(&base);
        base.exec(
            "INSERT INTO instincts (id, name, type, status, confidence, trigger_pattern, action, context_conditions, stats, created_at, updated_at, origin_session_id, origin_boot_count, cross_session_hit_count, migrated_at)
             VALUES ('instinct_test', 'Test', 'error_fix', 'active', 0.8, 'p', 'a', '[]', '{}', 1000, 1000, 'session_1', 5, 0, 2000)",
        );
        let row = &base.all("SELECT origin_session_id, origin_boot_count, cross_session_hit_count, migrated_at FROM instincts WHERE id = 'instinct_test'")[0];
        assert_eq!(
            row.get("origin_session_id"),
            Some(&Value::from("session_1"))
        );
        assert_eq!(row.get("origin_boot_count"), Some(&Value::Number(5.0)));
        assert_eq!(
            row.get("cross_session_hit_count"),
            Some(&Value::Number(0.0))
        );
        assert_eq!(row.get("migrated_at"), Some(&Value::Number(2000.0)));
        base.close();
    });
}

#[test]
fn should_create_instinct_scopes_table_with_covering_index() {
    run(async || {
        let base = Base::new();
        migrate(&base);
        for sql in [
            "SELECT name FROM sqlite_master WHERE type='table' AND name='instinct_scopes'",
            "SELECT name FROM sqlite_master WHERE type='index' AND name='idx_instinct_scopes_path'",
        ] {
            assert_eq!(base.all(sql).len(), 1, "{sql}");
        }
        base.close();
    });
}

#[test]
fn should_backfill_existing_instincts_with_universal_scope() {
    run(async || {
        let base = Base::new();
        base.insert("instinct_old_1", 1000);
        base.insert("instinct_old_2", 2000);
        migrate(&base);

        let scopes = base.all("SELECT * FROM instinct_scopes ORDER BY instinct_id");
        assert_eq!(scopes.len(), 2);
        for (row, id) in scopes.iter().zip(["instinct_old_1", "instinct_old_2"]) {
            assert_eq!(row.get("instinct_id"), Some(&Value::from(id)));
            assert_eq!(row.get("project_path"), Some(&Value::from("*")));
        }
        let migrated = base.all("SELECT migrated_at FROM instincts WHERE migrated_at IS NOT NULL");
        assert_eq!(migrated.len(), 2);
        base.close();
    });
}

#[test]
fn should_be_idempotent_when_run_twice() {
    run(async || {
        let base = Base::new();
        base.insert("instinct_idem", 1000);
        migrate(&base);
        let count = "SELECT COUNT(*) as cnt FROM instinct_scopes";
        let first = base.all(count)[0].get("cnt").cloned();

        // The migration's own `up`, past the runner.
        let up = migration_001_cross_session_provenance().up;
        base.db.with(&base.handle, move |c| up(c, SENT)).unwrap();

        assert_eq!(base.all(count)[0].get("cnt").cloned(), first);
        base.close();
    });
}

// ─── Storage ─────────────────────────────────────────────────────────────────

/// A `:memory:` storage whose maintenance lock is looked for in a temp home.
struct Store {
    _home: TempDir,
    db: Db,
    storage: LearningStorage,
}

impl Store {
    fn open() -> Store {
        let home = TempDir::new().unwrap();
        let db = Db::spawn().unwrap();
        let storage = LearningStorage::with_strada_home(db.clone(), ":memory:", home.join("home"));
        storage.initialize().unwrap();
        Store {
            _home: home,
            db,
            storage,
        }
    }

    fn create(&self, instinct: &Instinct, project: Option<&str>) {
        self.storage.create_instinct(instinct, project).unwrap();
    }

    fn held(&self, id: &str) -> Instinct {
        self.storage.get_instinct(id).unwrap().unwrap()
    }

    fn all(&self, sql: &str) -> Vec<Object> {
        let (_, handle) = self.storage.get_database().unwrap();
        let sql = sql.to_owned();
        self.db
            .with(&handle, move |c| sb_sqlite::all(c, &sql, &[]))
            .unwrap()
    }

    fn close(self) {
        self.storage.close().unwrap();
    }
}

#[test]
fn should_expose_the_database() {
    run(async || {
        let store = Store::open();
        assert!(store.storage.get_database().is_some());
        store.close();
    });
}

#[test]
fn should_write_provenance_columns_in_create_instinct() {
    run(async || {
        let store = Store::open();
        let mut instinct = make("instinct_prov_test");
        instinct.stats = stats(0.0, 5.0, 1.0, 0.83, 100.0);
        instinct.created_at = 5000.0;
        instinct.updated_at = 5000.0;
        instinct.origin_session_id = Some("session_xyz".into());
        instinct.origin_boot_count = Some(10.0);
        instinct.cross_session_hit_count = Some(7.0);
        instinct.migrated_at = Some(4000.0);
        store.create(&instinct, None);

        let got = store.held("instinct_prov_test");
        assert_eq!(got.origin_session_id, Some("session_xyz".into()));
        assert_eq!(got.origin_boot_count, Some(10.0));
        assert_eq!(got.cross_session_hit_count, Some(7.0));
        assert_eq!(got.migrated_at, Some(4000.0));
        store.close();
    });
}

fn scope_rows(store: &Store, id: &str) -> Vec<Object> {
    store.all(&format!(
        "SELECT * FROM instinct_scopes WHERE instinct_id = '{id}' ORDER BY project_path"
    ))
}

#[test]
fn should_insert_a_scope_row_when_project_path_provided() {
    run(async || {
        let store = Store::open();
        store.create(&make("instinct_scope_test"), Some("/my/project"));
        let rows = scope_rows(&store, "instinct_scope_test");
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].get("project_path"),
            Some(&Value::from("/my/project"))
        );
        assert_eq!(
            rows[0].get("instinct_id"),
            Some(&Value::from("instinct_scope_test"))
        );
        store.close();
    });
}

#[test]
fn should_not_insert_a_scope_row_without_project_path() {
    run(async || {
        let store = Store::open();
        store.create(&make("instinct_no_scope"), None);
        assert!(scope_rows(&store, "instinct_no_scope").is_empty());
        store.close();
    });
}

/// Project A, project B and a universal instinct.
fn scoped_store() -> Store {
    let store = Store::open();
    store.create(&make("instinct_projA"), Some(ALPHA));
    store.create(&make("instinct_projB"), Some("/projects/beta"));
    store.create(&make("instinct_universal"), None);
    store
        .storage
        .add_instinct_scope("instinct_universal", "*")
        .unwrap();
    store
}

fn ids(store: &Store, query: &ScopeQuery<'_>) -> Vec<String> {
    let mut ids: Vec<String> = store
        .storage
        .get_instincts_for_scope(query)
        .unwrap()
        .iter()
        .map(|i| i.id.as_str().to_owned())
        .collect();
    ids.sort();
    ids
}

fn filtered(filter: ScopeFilterMode, expected: &'static [&'static str]) {
    run(async move || {
        let store = scoped_store();
        assert_eq!(ids(&store, &ScopeQuery::new(ALPHA, filter)), expected);
        store.close();
    });
}

#[test]
fn returns_project_and_universal_instincts() {
    filtered(
        ScopeFilterMode::ProjectAndUniversal,
        &["instinct_projA", "instinct_universal"],
    );
}

#[test]
fn returns_only_project_instincts() {
    filtered(ScopeFilterMode::ProjectOnly, &["instinct_projA"]);
}

#[test]
fn returns_all_instincts() {
    filtered(
        ScopeFilterMode::All,
        &["instinct_projA", "instinct_projB", "instinct_universal"],
    );
}

fn within_30_days() -> ScopeQuery<'static> {
    let mut query = ScopeQuery::new(ALPHA, ScopeFilterMode::ProjectOnly);
    query.max_age_days = Some(30.0);
    query
}

#[test]
fn excludes_instincts_older_than_max_age_days() {
    run(async || {
        let store = scoped_store();
        store.create(&aged("instinct_old", 60.0), Some(ALPHA));
        assert_eq!(ids(&store, &within_30_days()), ["instinct_projA"]);
        store.close();
    });
}

#[test]
fn does_not_exclude_permanent_instincts_by_age() {
    run(async || {
        let store = scoped_store();
        let mut old = aged("instinct_perm_old", 120.0);
        old.status = "permanent".into();
        store.create(&old, Some(ALPHA));
        assert!(ids(&store, &within_30_days()).contains(&"instinct_perm_old".to_owned()));
        store.close();
    });
}

#[derive(Default)]
struct Recorded(RefCell<Vec<InstinctAgeExpiredEvent>>);

impl Emit<LearningEvent> for Recorded {
    fn emit(&self, event: &LearningEvent) {
        let LearningEvent::InstinctAgeExpired(e) = event else {
            panic!("another event");
        };
        self.0.borrow_mut().push(e.clone());
    }
}

#[test]
fn emits_age_expired_for_each_age_filtered_instinct() {
    run(async || {
        let store = scoped_store();
        store.create(&aged("instinct_age_event", 60.0), Some(ALPHA));
        let bus = Recorded::default();
        let mut query = within_30_days();
        query.event_bus = Some(&bus);
        store.storage.get_instincts_for_scope(&query).unwrap();

        let events = bus.0.borrow();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].instinct_id.as_str(), "instinct_age_event");
        assert_eq!(events[0].max_age_days, 30.0);
        assert!(events[0].age_days >= 59.0);
        assert!(events[0].timestamp > 0.0);
        store.close();
    });
}

#[test]
fn add_instinct_scope_inserts_a_row() {
    run(async || {
        let store = Store::open();
        store.create(&make("instinct_scope_add"), None);
        store
            .storage
            .add_instinct_scope("instinct_scope_add", "/projects/delta")
            .unwrap();
        let rows = scope_rows(&store, "instinct_scope_add");
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].get("project_path"),
            Some(&Value::from("/projects/delta"))
        );
        assert!(matches!(rows[0].get("created_at"), Some(Value::Number(at)) if *at > 0.0));
        store.close();
    });
}

fn add_scopes(store: &Store, id: &str, projects: &[&str]) {
    for project in projects {
        store.storage.add_instinct_scope(id, project).unwrap();
    }
}

#[test]
fn returns_distinct_non_universal_project_count() {
    run(async || {
        let store = Store::open();
        store.create(&make("instinct_count"), None);
        add_scopes(
            &store,
            "instinct_count",
            &["/projects/a", "/projects/b", "*"],
        );
        assert_eq!(
            store
                .storage
                .get_instinct_scope_count("instinct_count")
                .unwrap(),
            2.0
        );
        store.close();
    });
}

fn hit_store() -> Store {
    let store = Store::open();
    let mut instinct = make("instinct_hit");
    instinct.cross_session_hit_count = Some(0.0);
    store.create(&instinct, None);
    store
}

/// Counts `session` and reads the stored count.
fn hit(store: &Store, session: &str) -> Option<f64> {
    store
        .storage
        .increment_cross_session_hit_count("instinct_hit", session)
        .unwrap();
    store.held("instinct_hit").cross_session_hit_count
}

#[test]
fn increments_the_hit_count_by_one() {
    run(async || {
        let store = hit_store();
        assert_eq!(hit(&store, "session_1"), Some(1.0));
        store.close();
    });
}

#[test]
fn the_hit_count_is_idempotent_per_session() {
    run(async || {
        let store = hit_store();
        hit(&store, "session_1");
        assert_eq!(hit(&store, "session_1"), Some(1.0));
        assert_eq!(hit(&store, "session_2"), Some(2.0));
        store.close();
    });
}

#[test]
fn merge_keeps_the_winner_and_soft_retires_the_loser() {
    run(async || {
        let store = Store::open();
        let mut winner = make("instinct_winner");
        winner.name = "Winner".into();
        winner.confidence = 0.9;
        let mut loser = make("instinct_loser");
        loser.name = "Loser".into();
        loser.confidence = 0.7;
        store.create(&winner, Some("/projects/a"));
        store.create(&loser, Some("/projects/b"));
        add_scopes(&store, "instinct_loser", &["/projects/c"]);

        store
            .storage
            .merge_instincts("instinct_winner", "instinct_loser")
            .unwrap();

        assert_eq!(
            store.held("instinct_winner").name.to_string_lossy(),
            "Winner"
        );
        let loser = store.held("instinct_loser");
        assert_eq!(loser.status.as_str(), "deprecated");
        assert_eq!(loser.evolved_to.as_deref(), Some("instinct_winner"));
        let paths: Vec<Value> = scope_rows(&store, "instinct_winner")
            .iter()
            .filter_map(|row| row.get("project_path").cloned())
            .collect();
        for path in ["/projects/a", "/projects/b", "/projects/c"] {
            assert!(paths.contains(&Value::from(path)), "{path}");
        }
        store.close();
    });
}

// ─── Matcher and retriever ───────────────────────────────────────────────────

fn matcher(store: &Store) -> PatternMatcher {
    PatternMatcher::new(store.storage.clone(), PatternMatcherOptions::default())
}

fn scope(filter: ScopeFilterMode, recency_boost: f64, scope_boost: f64) -> ScopeContext {
    ScopeContext {
        project_path: ALPHA.into(),
        scope_filter: filter,
        user_id: None,
        max_age_days: None,
        recency_boost,
        scope_boost,
        current_boot_count: None,
        current_session_id: None,
    }
}

fn alpha_only(recency_boost: f64, scope_boost: f64) -> ScopeContext {
    scope(ScopeFilterMode::ProjectOnly, recency_boost, scope_boost)
}

async fn similar(
    matcher: &PatternMatcher,
    text: &str,
    scope: Option<ScopeContext>,
    min_similarity: Option<f64>,
) -> Vec<PatternMatch> {
    matcher
        .find_similar_instincts(
            text.into(),
            SimilarOptions {
                scope,
                min_similarity,
                ..Default::default()
            },
        )
        .await
        .unwrap()
}

fn id_of(found: &PatternMatch) -> &str {
    found.instinct.as_ref().unwrap().id.as_str()
}

#[test]
fn uses_get_instincts_for_scope_when_scope_provided() {
    run(async || {
        let store = Store::open();
        let trigger = "fix typescript import error";
        store.create(&triggered("instinct_scope_a", trigger), Some(ALPHA));
        let results = similar(&matcher(&store), trigger, Some(alpha_only(1.0, 1.1)), None).await;
        assert!(!results.is_empty());
        assert_eq!(id_of(&results[0]), "instinct_scope_a");
        store.close();
    });
}

#[test]
fn uses_get_instincts_without_scope() {
    run(async || {
        let store = Store::open();
        let trigger = "fix typescript import error";
        store.create(&triggered("instinct_no_scope_compat", trigger), None);
        assert!(
            !similar(&matcher(&store), trigger, None, None)
                .await
                .is_empty()
        );
        store.close();
    });
}

#[test]
fn applies_scope_boost_to_same_project_matches() {
    run(async || {
        let store = Store::open();
        let trigger = "handle null reference";
        store.create(&triggered("instinct_boost", trigger), Some(ALPHA));
        let matcher = matcher(&store);
        let plain = similar(&matcher, trigger, None, None).await;
        let boosted = similar(&matcher, trigger, Some(alpha_only(1.0, 1.5)), None).await;
        let first = |found: &[PatternMatch]| found.first().map_or(0.0, |m| m.confidence);
        assert!(first(&boosted) > first(&plain));
        store.close();
    });
}

#[test]
fn applies_recency_boost_by_age() {
    run(async || {
        let store = Store::open();
        let recent = triggered("instinct_recent", "optimize database query for performance");
        store.create(&recent, Some(ALPHA));
        let mut old = aged("instinct_old_recency", 300.0);
        old.trigger_pattern = "optimize database query for speed".into();
        store.create(&old, Some(ALPHA));

        let results = similar(
            &matcher(&store),
            "optimize database query for speed and performance",
            Some(alpha_only(1.5, 1.0)),
            Some(0.3),
        )
        .await;
        let confidence = |id: &str| results.iter().find(|m| id_of(m) == id).unwrap().confidence;
        assert!(confidence("instinct_recent") > confidence("instinct_old_recency"));
        store.close();
    });
}

#[test]
fn triggers_eager_dedup_at_high_similarity() {
    run(async || {
        let store = Store::open();
        let trigger = "fix typescript import error in module";
        for (id, confidence) in [("instinct_dedup_1", 0.9), ("instinct_dedup_2", 0.7)] {
            let mut held = triggered(id, trigger);
            held.confidence = confidence;
            store.create(&held, Some(ALPHA));
        }
        similar(&matcher(&store), trigger, Some(alpha_only(1.0, 1.0)), None).await;

        assert_eq!(store.held("instinct_dedup_1").status.as_str(), "active");
        let loser = store.held("instinct_dedup_2");
        assert_eq!(loser.status.as_str(), "deprecated");
        assert_eq!(loser.evolved_to.as_deref(), Some("instinct_dedup_1"));
        store.close();
    });
}

fn retriever(store: &Store, scope: Option<ScopeContext>) -> InstinctRetriever {
    let options = InstinctRetrieverOptions {
        storage: scope.is_some().then(|| store.storage.clone()),
        scope_context: scope,
        ..Default::default()
    };
    InstinctRetriever::new(matcher(store), options)
}

async fn insights(retriever: &InstinctRetriever, task: &str) -> InsightResult {
    retriever
        .get_insights_for_task(task.into(), None, None)
        .await
        .unwrap()
}

/// Whether one line of `text` holds the parts in this order (`a.*b.*c`).
fn holds_in_order(text: &str, parts: &[&str]) -> bool {
    text.lines().any(|line| {
        parts
            .iter()
            .try_fold(line, |rest, part| {
                rest.split_once(part).map(|(_, after)| after)
            })
            .is_some()
    })
}

#[test]
fn includes_the_provenance_bracket() {
    run(async || {
        let store = Store::open();
        let mut held = advising(
            "instinct_prov_format",
            "handle null reference",
            "Add null check",
            stats(10.0, 8.0, 2.0, 0.8, 100.0),
        );
        held.confidence = 0.85;
        held.origin_boot_count = Some(3.0);
        held.origin_session_id = Some("session_prev".into());
        held.cross_session_hit_count = Some(5.0);
        held.created_at = now() - 2.0 * DAY;
        held.updated_at = held.created_at;
        store.create(&held, Some(ALPHA));

        let mut context = alpha_only(1.0, 1.0);
        context.current_boot_count = Some(10.0);
        context.current_session_id = Some("session_current".into());
        let result = insights(&retriever(&store, Some(context)), "handle null reference").await;

        assert!(!result.insights.is_empty());
        let first = result.insights[0].to_string_lossy();
        assert!(
            holds_in_order(&first, &["[boot #3", "ago", "sessions]"]),
            "{first}"
        );
        store.close();
    });
}

#[test]
fn omits_the_provenance_bracket_without_provenance() {
    run(async || {
        let store = Store::open();
        let mut held = advising(
            "instinct_no_prov",
            "handle null reference",
            "Add null check",
            stats(10.0, 8.0, 2.0, 0.8, 100.0),
        );
        held.confidence = 0.85;
        store.create(&held, None);
        let result = insights(&retriever(&store, None), "handle null reference").await;
        assert!(!result.insights.is_empty());
        assert!(!result.insights[0].to_string_lossy().contains("[boot #"));
        store.close();
    });
}

#[test]
fn passes_the_scope_context_to_find_similar_instincts() {
    run(async || {
        let store = Store::open();
        let held = advising(
            "instinct_pass_scope",
            "validate user input",
            "Add input validation",
            stats(5.0, 4.0, 1.0, 0.8, 50.0),
        );
        store.create(&held, Some(ALPHA));
        let context = alpha_only(1.0, 1.1);
        let retriever = retriever(&store, Some(context.clone()));

        sb_learning::test_hooks::record_similar_calls();
        insights(&retriever, "validate user input").await;
        let calls = sb_learning::test_hooks::take_similar_calls();

        assert!(calls.contains(&("validate user input".into(), Some(context))));
        store.close();
    });
}

#[test]
fn increments_the_hit_count_of_cross_session_instincts() {
    run(async || {
        let store = Store::open();
        let mut held = advising(
            "instinct_hit_count",
            "optimize database query",
            "Add index",
            stats(5.0, 4.0, 1.0, 0.8, 50.0),
        );
        held.origin_boot_count = Some(1.0);
        held.origin_session_id = Some("session_old".into());
        held.cross_session_hit_count = Some(0.0);
        store.create(&held, Some(ALPHA));

        let mut context = alpha_only(1.0, 1.0);
        context.current_boot_count = Some(5.0);
        context.current_session_id = Some("session_current".into());
        insights(&retriever(&store, Some(context)), "optimize database query").await;

        assert_eq!(
            store.held("instinct_hit_count").cross_session_hit_count,
            Some(1.0)
        );
        store.close();
    });
}

#[test]
fn bootstrap_wiring_retrieves_with_provenance() {
    run(async || {
        let store = Store::open();
        let (db, handle) = store.storage.get_database().unwrap();
        // May skip what `initialize` already brought up to date; it must not fail.
        MigrationRunner::new(db, handle, ":memory:")
            .run(vec![migration_001_cross_session_provenance()])
            .unwrap();

        let mut context = scope(ScopeFilterMode::ProjectAndUniversal, 1.0, 1.1);
        context.project_path = "/projects/integration-test".into();
        context.max_age_days = Some(90.0);
        context.current_boot_count = Some(5.0);
        context.current_session_id = Some("boot-5".into());

        let bus = typed_event_bus::<LearningEvent>();
        let matcher = PatternMatcher::new(
            store.storage.clone(),
            PatternMatcherOptions {
                embedder: None,
                event_bus: Some(Rc::new(bus.clone())),
            },
        );

        let mut held = advising(
            "instinct_integration",
            "handle null reference in service",
            "Add null safety checks",
            stats(5.0, 4.0, 1.0, 0.8, 100.0),
        );
        held.confidence = 0.85;
        held.origin_boot_count = Some(2.0);
        held.origin_session_id = Some("session_old".into());
        held.cross_session_hit_count = Some(3.0);
        store.create(&held, Some("/projects/integration-test"));

        let retriever = InstinctRetriever::new(
            matcher,
            InstinctRetrieverOptions {
                scope_context: Some(context),
                storage: Some(store.storage.clone()),
                ..Default::default()
            },
        );
        let result = insights(&retriever, "handle null reference in service").await;
        assert!(!result.insights.is_empty());
        assert!(result.insights[0].to_string_lossy().contains("[boot #2"));
        assert!(
            result
                .matched_instinct_ids
                .contains(&"instinct_integration".to_owned())
        );
        bus.shutdown().await;
        store.close();
    });
}

// ─── Scope promotion ─────────────────────────────────────────────────────────

#[test]
fn promotes_to_universal_when_learned_in_enough_projects() {
    run(async || {
        let store = Store::open();
        let id = "instinct_promo_test";
        store.create(&triggered(id, "test promotion pattern"), None);
        add_scopes(&store, id, &["/projects/a", "/projects/b", "/projects/c"]);
        assert_eq!(store.storage.get_instinct_scope_count(id).unwrap(), 3.0);
        add_scopes(&store, id, &["*"]);
        let universal = store.all(
            "SELECT * FROM instinct_scopes WHERE instinct_id = 'instinct_promo_test' AND project_path = '*'",
        );
        assert_eq!(universal.len(), 1);
        assert_eq!(universal[0].get("project_path"), Some(&Value::from("*")));
        store.close();
    });
}

#[test]
fn fires_scope_promoted_when_the_threshold_is_reached() {
    run(async || {
        let store = Store::open();
        let bus = typed_event_bus::<LearningEvent>();
        let promoted: Rc<RefCell<Vec<InstinctScopeEvent>>> = Rc::default();
        let sink = promoted.clone();
        let listener: BusListener<LearningEvent> = Rc::new(move |event| {
            if let LearningEvent::InstinctScopePromoted(e) = event {
                sink.borrow_mut().push((**e).clone());
            }
            Handled::Done(Ok(()))
        });
        bus.on("instinct:scope_promoted", &listener);

        let config = LearningConfig {
            db_path: ":memory:".to_owned(),
            enabled: true,
            batch_size: 10.0,
            detection_interval_ms: 60_000.0,
            evolution_interval_ms: 60_000.0,
            min_confidence_for_creation: 0.1,
            max_instincts: 1000.0,
            ..DEFAULT_LEARNING_CONFIG.clone()
        };
        let pipeline =
            LearningPipeline::new(store.storage.clone(), config, None, None, Some(bus.clone()))
                .unwrap();
        pipeline.set_promotion_threshold(1.0);
        pipeline.set_project_path("/projects/promo-test");

        let created = pipeline
            .create_instinct(NewInstinct {
                name: "Scope promo event test".into(),
                r#type: "error_fix".into(),
                status: "proposed".into(),
                confidence: 0.6,
                trigger_pattern: "unique scope promo event pattern test string".into(),
                action: r#"{"description":"test"}"#.into(),
                context_conditions: Vec::new(),
                scope_type: None,
                user_id: None,
            })
            .unwrap();

        {
            let events = promoted.borrow();
            let last = events.last().expect("a promotion");
            assert!(last.promoted_to_universal);
            assert_eq!(last.instinct.id, created.id);
            assert_eq!(last.project_path, "/projects/promo-test");
        }
        let universal = store.all(&format!(
            "SELECT * FROM instinct_scopes WHERE instinct_id = '{}' AND project_path = '*'",
            created.id.as_str()
        ));
        assert_eq!(universal.len(), 1);
        pipeline.stop();
        bus.shutdown().await;
        store.close();
    });
}

// ─── Retrieval metrics ───────────────────────────────────────────────────────

#[test]
fn records_retrieval_metrics_once() {
    run(async || {
        let store = Store::open();
        let held = advising(
            "instinct_metrics_test",
            "fix broken test",
            "Fix the test",
            stats(3.0, 2.0, 1.0, 0.67, 50.0),
        );
        store.create(&held, Some(ALPHA));
        let dir = TempDir::new().unwrap();
        let metrics = Rc::new(MetricsStorage::new(
            store.db.clone(),
            dir.join("metrics.db"),
        ));
        metrics.initialize().unwrap();
        let retriever = InstinctRetriever::new(
            matcher(&store),
            InstinctRetrieverOptions {
                scope_context: Some(alpha_only(1.0, 1.0)),
                storage: Some(store.storage.clone()),
                metrics_recorder: Some(Rc::new(MetricsRecorder::new(metrics.clone()))),
                ..Default::default()
            },
        );

        insights(&retriever, "fix broken test").await;

        let rows = metrics.get_retrieval_metrics(None).unwrap();
        assert_eq!(rows.len(), 1);
        for number in [
            rows[0].retrieval_time_ms,
            rows[0].instincts_scanned,
            rows[0].scope_filtered,
            rows[0].insights_returned,
        ] {
            assert!(number.is_finite());
        }
        metrics.close().unwrap();
        store.close();
    });
}

#[test]
fn does_not_fail_without_a_metrics_recorder() {
    run(async || {
        let store = Store::open();
        let held = advising(
            "instinct_no_metrics",
            "fix broken test no metrics",
            "Fix",
            stats(1.0, 1.0, 0.0, 1.0, 50.0),
        );
        store.create(&held, None);
        let result = insights(&retriever(&store, None), "fix broken test no metrics").await;
        assert!(!result.insights.is_empty());
        store.close();
    });
}
