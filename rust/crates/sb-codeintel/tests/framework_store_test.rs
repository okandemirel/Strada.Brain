//! `intelligence/framework/framework-knowledge-store.test.ts`.

#![allow(clippy::unwrap_used)]

mod framework_helpers;

use std::rc::Rc;

use framework_helpers::*;
use sb_codeintel::intelligence::framework::framework_knowledge_store::{
    FrameworkKnowledgeStore, compute_snapshot_fingerprint,
};
use sb_codeintel::intelligence::framework::framework_types::*;
use sb_js::json::Value;
use sb_replay::TempDir;

fn make_snapshot(package_id: &str) -> FrameworkApiSnapshot {
    FrameworkApiSnapshot {
        package_id: package_id.to_owned(),
        package_name: js("Strada.Core"),
        version: Value::from("1.0.0"),
        git_hash: Value::from("abc123"),
        namespaces: strings(&["Strada.Core"]),
        base_classes: vec![(js("MonoBehaviour"), strings(&["PlayerController"]))],
        attributes: vec![(js("Serializable"), strings(&["HealthData"]))],
        interfaces: vec![InterfaceInfo {
            name: js("ISystem"),
            namespace: js("Strada.Core.ECS"),
            methods: strings(&["OnUpdate"]),
        }],
        enums: vec![EnumInfo {
            name: js("GameState"),
            namespace: js("Strada.Core"),
            values: strings(&["Playing", "Paused"]),
        }],
        classes: vec![ClassInfo {
            name: js("SystemBase"),
            namespace: js("Strada.Core.ECS"),
            base_types: vec![],
            is_abstract: true,
        }],
        structs: vec![StructInfo {
            name: js("Vector3"),
            namespace: js("Strada.Core.Math"),
            base_types: vec![],
        }],
        exported_functions: vec![],
        tools: vec![],
        resources: vec![],
        prompts: vec![],
        extracted_at: 1_768_471_200_000.0, // 2026-01-15T10:00:00Z
        source_path: "/projects/strada-core".to_owned(),
        source_origin: "local".to_owned(),
        source_language: "csharp".to_owned(),
        file_count: 42.0,
    }
}

/// The overrides most cases use.
fn at(
    package_id: &str,
    source_path: &str,
    origin: &str,
    version: &str,
    when: f64,
) -> FrameworkApiSnapshot {
    FrameworkApiSnapshot {
        source_path: source_path.to_owned(),
        source_origin: origin.to_owned(),
        version: Value::from(version),
        extracted_at: when,
        ..make_snapshot(package_id)
    }
}

fn versioned(version: &str, when: f64) -> FrameworkApiSnapshot {
    FrameworkApiSnapshot {
        version: Value::from(version),
        extracted_at: when,
        ..make_snapshot("core")
    }
}

const JAN_1: f64 = 1_767_225_600_000.0;
const JAN_2: f64 = 1_767_312_000_000.0;
const JAN_3: f64 = 1_767_398_400_000.0;
const FEB_1: f64 = 1_769_904_000_000.0;
const MAR_1: f64 = 1_772_323_200_000.0;
const DAY: f64 = 86_400_000.0;

struct Fixture {
    store: FrameworkKnowledgeStore,
    db: String,
    dir: TempDir,
}

fn fixture() -> Fixture {
    let dir = TempDir::new().unwrap();
    let db = dir.join("test.db");
    Fixture {
        store: open_store(&db),
        db,
        dir,
    }
}

fn latest(
    store: &FrameworkKnowledgeStore,
    package: &str,
    path: Option<&str>,
) -> Option<FrameworkApiSnapshot> {
    store.get_latest_snapshot(package, path).unwrap()
}

fn version(snapshot: Option<FrameworkApiSnapshot>) -> Value {
    snapshot.unwrap().version
}

fn put(store: &FrameworkKnowledgeStore, snapshot: &FrameworkApiSnapshot) {
    store.store_snapshot(snapshot, None).unwrap();
}

fn needs(
    store: &FrameworkKnowledgeStore,
    version: Option<&str>,
    hash: Option<&str>,
    content: Option<&str>,
    path: Option<&str>,
) -> bool {
    let value = |v: Option<&str>| v.map_or(Value::Null, Value::from);
    store
        .needs_sync("core", &value(version), &value(hash), content, path)
        .unwrap()
}

fn print_of(snapshot: &FrameworkApiSnapshot) -> String {
    compute_snapshot_fingerprint(snapshot).unwrap()
}

// ─── Storage & retrieval ────────────────────────────────────────────────────

#[test]
fn stores_and_retrieves_a_snapshot() {
    let f = fixture();
    put(&f.store, &make_snapshot("core"));

    let got = latest(&f.store, "core", None).unwrap();
    assert_eq!(got.package_id, "core");
    assert_eq!(got.package_name, js("Strada.Core"));
    assert_eq!(got.version, Value::from("1.0.0"));
    assert_eq!(got.git_hash, Value::from("abc123"));
    assert_eq!(got.file_count, 42.0);
    assert_eq!(got.source_origin, "local");
    assert_eq!(got.source_language, "csharp");
}

#[test]
fn preserves_map_fields_base_classes_attributes_across_serialize_deserialize() {
    let f = fixture();
    put(&f.store, &make_snapshot("core"));

    let got = latest(&f.store, "core", None).unwrap();
    assert_eq!(
        lookup(&got.base_classes, "MonoBehaviour"),
        Some(&strings(&["PlayerController"]))
    );
    assert_eq!(
        lookup(&got.attributes, "Serializable"),
        Some(&strings(&["HealthData"]))
    );
}

#[test]
fn preserves_array_fields_interfaces_enums_classes_structs() {
    let f = fixture();
    put(&f.store, &make_snapshot("core"));

    let got = latest(&f.store, "core", None).unwrap();
    assert_eq!(got.interfaces.len(), 1);
    assert_eq!(got.interfaces[0].name, js("ISystem"));
    assert_eq!(got.enums.len(), 1);
    assert_eq!(got.enums[0].values, strings(&["Playing", "Paused"]));
    assert_eq!(got.classes.len(), 1);
    assert!(got.classes[0].is_abstract);
    assert_eq!(got.structs.len(), 1);
}

#[test]
fn preserves_extracted_at_as_a_date() {
    let f = fixture();
    put(&f.store, &make_snapshot("core"));

    let got = latest(&f.store, "core", None).unwrap();
    assert_eq!(got.extracted_at, 1_768_471_200_000.0);
}

#[test]
fn returns_null_for_a_non_existent_package() {
    let f = fixture();
    assert_eq!(latest(&f.store, "modules", None), None);
}

// ─── History management ─────────────────────────────────────────────────────

#[test]
fn get_latest_snapshot_returns_the_most_recent_snapshot() {
    let f = fixture();
    put(&f.store, &versioned("1.0.0", JAN_1));
    put(&f.store, &versioned("2.0.0", FEB_1));

    assert_eq!(
        version(latest(&f.store, "core", None)),
        Value::from("2.0.0")
    );
}

// ─── Metadata ───────────────────────────────────────────────────────────────

#[test]
fn stores_and_retrieves_metadata() {
    let f = fixture();
    put(&f.store, &make_snapshot("core"));

    let meta = f.store.get_metadata("core").unwrap().unwrap();
    assert_eq!(meta.package_id, Value::from("core"));
    assert_eq!(meta.last_version, Value::from("1.0.0"));
    assert_eq!(meta.last_git_hash, Value::from("abc123"));
    assert_eq!(meta.sync_count, Value::from(1.0));
}

#[test]
fn increments_sync_count_on_each_store_snapshot_call() {
    let f = fixture();
    for when in [JAN_1, FEB_1, MAR_1] {
        put(&f.store, &versioned("1.0.0", when));
    }

    let meta = f.store.get_metadata("core").unwrap().unwrap();
    assert_eq!(meta.sync_count, Value::from(3.0));
}

#[test]
fn returns_null_metadata_for_a_non_existent_package() {
    let f = fixture();
    assert_eq!(f.store.get_metadata("mcp").unwrap(), None);
}

// ─── needsSync ──────────────────────────────────────────────────────────────

#[test]
fn needs_sync_returns_true_when_no_metadata_exists() {
    let f = fixture();
    assert!(needs(&f.store, Some("1.0.0"), Some("abc123"), None, None));
}

#[test]
fn needs_sync_returns_true_when_git_hash_changes() {
    let f = fixture();
    put(&f.store, &make_snapshot("core"));
    assert!(needs(&f.store, Some("1.0.0"), Some("def456"), None, None));
}

#[test]
fn needs_sync_returns_true_when_version_changes() {
    let f = fixture();
    put(&f.store, &make_snapshot("core"));
    assert!(needs(&f.store, Some("2.0.0"), Some("abc123"), None, None));
}

#[test]
fn needs_sync_returns_false_when_version_and_hash_match() {
    let f = fixture();
    put(&f.store, &make_snapshot("core"));
    assert!(!needs(&f.store, Some("1.0.0"), Some("abc123"), None, None));
}

// ─── Pruning ────────────────────────────────────────────────────────────────

fn put_history(store: &FrameworkKnowledgeStore, package: &str, name: &str, count: u32) {
    for i in 0..count {
        put(
            store,
            &FrameworkApiSnapshot {
                package_name: js(name),
                version: Value::from(format!("{i}.0.0").as_str()),
                extracted_at: JAN_1 + f64::from(i) * DAY,
                ..make_snapshot(package)
            },
        );
    }
}

#[test]
fn prune_history_keeps_only_the_n_most_recent_snapshots_per_package() {
    let f = fixture();
    put_history(&f.store, "core", "Strada.Core", 8);

    f.store.prune_history(3.0).unwrap();

    assert_eq!(
        version(latest(&f.store, "core", None)),
        Value::from("7.0.0")
    );
    assert_eq!(
        version(previous_snapshot(&f.store, &f.db, "core", None)),
        Value::from("6.0.0")
    );
}

#[test]
fn prune_history_with_default_keep_count_5_works_correctly() {
    let f = fixture();
    put_history(&f.store, "core", "Strada.Core", 10);

    f.store.prune_history(5.0).unwrap();

    assert!(stored_package_ids(&f.db).contains(&"core".to_owned()));
    assert_eq!(
        version(latest(&f.store, "core", None)),
        Value::from("9.0.0")
    );
}

#[test]
fn prune_history_handles_multiple_packages_independently() {
    let f = fixture();
    put_history(&f.store, "core", "Strada.Core", 5);
    put_history(&f.store, "modules", "Strada.Modules", 5);

    f.store.prune_history(2.0).unwrap();

    assert_eq!(
        version(latest(&f.store, "core", None)),
        Value::from("4.0.0")
    );
    assert_eq!(
        version(latest(&f.store, "modules", None)),
        Value::from("4.0.0")
    );
}

// ─── Edge cases ─────────────────────────────────────────────────────────────

#[test]
fn handles_snapshots_with_null_version_and_git_hash() {
    let f = fixture();
    put(
        &f.store,
        &FrameworkApiSnapshot {
            version: Value::Null,
            git_hash: Value::Null,
            ..make_snapshot("core")
        },
    );

    let got = latest(&f.store, "core", None).unwrap();
    assert_eq!(got.version, Value::Null);
    assert_eq!(got.git_hash, Value::Null);
}

#[test]
fn handles_empty_maps_in_base_classes_and_attributes() {
    let f = fixture();
    put(
        &f.store,
        &FrameworkApiSnapshot {
            base_classes: vec![],
            attributes: vec![],
            ..make_snapshot("core")
        },
    );

    let got = latest(&f.store, "core", None).unwrap();
    assert_eq!(got.base_classes.len(), 0);
    assert_eq!(got.attributes.len(), 0);
}

#[test]
fn handles_empty_arrays_in_all_collection_fields() {
    let f = fixture();
    put(
        &f.store,
        &FrameworkApiSnapshot {
            namespaces: vec![],
            interfaces: vec![],
            enums: vec![],
            classes: vec![],
            structs: vec![],
            ..make_snapshot("core")
        },
    );

    let got = latest(&f.store, "core", None).unwrap();
    assert!(got.namespaces.is_empty());
    assert!(got.interfaces.is_empty());
    assert!(got.enums.is_empty());
}

#[test]
fn initialize_can_be_called_multiple_times_create_if_not_exists() {
    let f = fixture();
    f.store.initialize().unwrap();
    f.store.initialize().unwrap();
}

// ─── needsSync content fingerprint ──────────────────────────────────────────

#[test]
fn returns_true_when_version_and_hash_match_but_the_extracted_api_content_differs() {
    let f = fixture();
    let stored = make_snapshot("core");
    put(&f.store, &stored);

    let mut edited = make_snapshot("core");
    edited.classes.push(ClassInfo {
        name: js("NetworkSystemBase"),
        namespace: js("Strada.Core.ECS"),
        base_types: strings(&["SystemBase"]),
        is_abstract: true,
    });

    assert_ne!(print_of(&edited), print_of(&stored));
    let (v, h) = (Some("1.0.0"), Some("abc123"));
    assert!(needs(&f.store, v, h, Some(&print_of(&edited)), None));
    assert!(!needs(&f.store, v, h, Some(&print_of(&stored)), None));
}

#[test]
fn stores_the_content_fingerprint_in_metadata_and_ignores_extraction_time_in_it() {
    let f = fixture();
    let a = versioned("1.0.0", JAN_1);
    let b = FrameworkApiSnapshot {
        source_path: "/elsewhere".to_owned(),
        ..versioned("1.0.0", FEB_1)
    };
    assert_eq!(print_of(&a), print_of(&b));

    put(&f.store, &a);
    let meta = f.store.get_metadata("core").unwrap().unwrap();
    assert_eq!(meta.last_content_hash, Value::from(print_of(&a).as_str()));
}

#[test]
fn returns_true_when_no_signal_at_all_can_distinguish_the_snapshots() {
    let f = fixture();
    put(
        &f.store,
        &FrameworkApiSnapshot {
            version: Value::Null,
            git_hash: Value::Null,
            ..make_snapshot("core")
        },
    );
    assert!(needs(&f.store, None, None, None, None));
}

#[test]
fn returns_true_when_the_stored_row_predates_fingerprints_nothing_to_compare_against() {
    let f = fixture();
    put(&f.store, &make_snapshot("core"));
    // Simulate a row written before the column existed.
    raw_exec(
        &f.db,
        "UPDATE framework_metadata SET last_content_hash = NULL WHERE package_id = 'core'",
    );
    let meta = f.store.get_metadata("core").unwrap().unwrap();
    assert_eq!(meta.last_content_hash, Value::Null);
    assert!(needs(
        &f.store,
        Some("1.0.0"),
        Some("abc123"),
        Some("anything"),
        None
    ));
}

// ─── Per-source keying ──────────────────────────────────────────────────────

#[test]
fn does_not_let_a_git_clone_answer_for_the_project_s_installed_package() {
    let f = fixture();
    let installed = "/projects/game/Packages/Strada.Core";
    put(
        &f.store,
        &at("core", installed, "local", "1.0.0", 1_768_471_200_000.0),
    );
    // The git fallback clones the SAME package elsewhere, later.
    put(
        &f.store,
        &FrameworkApiSnapshot {
            file_count: 7.0,
            ..at(
                "core",
                "/cache/strada-core",
                "git-clone",
                "9.9.9",
                1_769_940_000_000.0,
            )
        },
    );

    let answered = latest(&f.store, "core", None).unwrap();
    assert_eq!(answered.source_path, installed);
    assert_eq!(answered.version, Value::from("1.0.0"));
    // …and the clone is still readable when asked for by name.
    assert_eq!(
        version(latest(&f.store, "core", Some("/cache/strada-core"))),
        Value::from("9.9.9")
    );
    // "Live" means installed: a clone never claims it.
    assert_eq!(
        live_snapshot(&f.store, &f.db, "core").unwrap().source_path,
        installed
    );
    assert_eq!(
        f.store.get_live_source_path("core").unwrap().as_deref(),
        Some(installed)
    );
}

#[test]
fn keeps_sync_bookkeeping_per_source_so_one_source_s_sync_does_not_silence_the_other() {
    let f = fixture();
    let first = FrameworkApiSnapshot {
        source_path: "/a".to_owned(),
        git_hash: Value::from("aaa"),
        ..make_snapshot("core")
    };
    put(&f.store, &first);
    let first_print = print_of(&first);
    let (v, h) = (Some("1.0.0"), Some("aaa"));
    assert!(!needs(&f.store, v, h, Some(&first_print), Some("/a")));
    // A DIFFERENT source with the same version and hash has never been synced.
    assert!(needs(&f.store, v, h, Some(&first_print), Some("/b")));

    let second = FrameworkApiSnapshot {
        source_path: "/b".to_owned(),
        git_hash: Value::from("aaa"),
        file_count: 9.0,
        ..make_snapshot("core")
    };
    put(&f.store, &second);
    assert!(!needs(&f.store, v, h, Some(&print_of(&second)), Some("/b")));
    // …and /a is still considered synced, not re-extracted because /b moved.
    assert!(!needs(&f.store, v, h, Some(&first_print), Some("/a")));
}

#[test]
fn compares_drift_within_one_source_guard() {
    let f = fixture();
    put(&f.store, &at("core", "/a", "local", "1.0.0", JAN_1));
    put(&f.store, &at("core", "/b", "local", "2.0.0", JAN_2));
    put(&f.store, &at("core", "/a", "local", "1.1.0", JAN_3));
    assert_eq!(
        version(latest(&f.store, "core", Some("/a"))),
        Value::from("1.1.0")
    );
    // The previous snapshot OF THAT SOURCE, not of whatever synced in between.
    assert_eq!(
        version(previous_snapshot(&f.store, &f.db, "core", Some("/a"))),
        Value::from("1.0.0")
    );
}

#[test]
fn without_a_local_source_knowledge_from_a_clone_is_still_served_labelled_as_a_clone_guard() {
    let f = fixture();
    put(
        &f.store,
        &FrameworkApiSnapshot {
            source_path: "/cache/mcp".to_owned(),
            source_origin: "git-clone".to_owned(),
            ..make_snapshot("mcp")
        },
    );
    assert_eq!(
        latest(&f.store, "mcp", None).unwrap().source_origin,
        "git-clone"
    );
    // But nothing claims it is installed here.
    assert_eq!(live_snapshot(&f.store, &f.db, "mcp"), None);
    assert_eq!(f.store.get_live_source_path("mcp").unwrap(), None);
}

const LEGACY_SCHEMA: &str = "
  CREATE TABLE framework_snapshots (
    package_id TEXT NOT NULL, package_name TEXT NOT NULL, version TEXT, git_hash TEXT,
    snapshot_json TEXT NOT NULL, extracted_at INTEGER NOT NULL, source_path TEXT NOT NULL,
    source_origin TEXT NOT NULL, source_language TEXT NOT NULL, file_count INTEGER NOT NULL,
    schema_version INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (package_id, extracted_at)
  );
  CREATE TABLE framework_metadata (
    package_id TEXT PRIMARY KEY, last_sync_at INTEGER, last_version TEXT,
    last_git_hash TEXT, last_content_hash TEXT, sync_count INTEGER DEFAULT 0
  );
";

#[test]
fn attributes_an_older_database_s_bookkeeping_to_the_source_its_snapshot_names() {
    let f = fixture();
    let db = f.dir.join("legacy.db");
    let source = "/projects/game/Strada.Core";
    raw_exec(&db, LEGACY_SCHEMA);
    raw_exec(
        &db,
        r#"INSERT INTO framework_snapshots VALUES ('core', 'Strada.Core', '1.0.0', 'aaa',
             '{"packageName":"Strada.Core","version":"1.0.0","gitHash":"aaa"}', 1000,
             '/projects/game/Strada.Core', 'local', 'csharp', 42, 1);
           INSERT INTO framework_metadata VALUES ('core', 1000, '1.0.0', 'aaa', 'print-1', 3);"#,
    );

    let upgraded = open_store(&db);
    let meta = upgraded
        .get_source_metadata("core", source)
        .unwrap()
        .unwrap();
    assert_eq!(meta.last_version, Value::from("1.0.0"));
    assert_eq!(meta.last_git_hash, Value::from("aaa"));
    assert_eq!(meta.last_content_hash, Value::from("print-1"));
    assert_eq!(meta.sync_count, Value::from(3.0));
    // The local source it named is the live one.
    assert_eq!(
        upgraded.get_live_source_path("core").unwrap().as_deref(),
        Some(source)
    );
    // …so nothing is re-extracted just because the schema grew.
    assert!(!needs(
        &upgraded,
        Some("1.0.0"),
        Some("aaa"),
        Some("print-1"),
        Some(source)
    ));
    upgraded.close().unwrap();
}

// ─── Per-project source bindings ────────────────────────────────────────────

const PROJECT_A: &str = "/projects/a";
const PROJECT_B: &str = "/projects/b";
const SHARED: &str = "/shared/framework-cache/core";

fn binding_for(project_id: &str, source_path: Option<&'static str>) -> FrameworkSourceBinding {
    FrameworkSourceBinding {
        project_id: project_id.to_owned(),
        resolve: Rc::new(move |_| source_path.map(str::to_owned)),
    }
}

fn seen(
    store: &FrameworkKnowledgeStore,
    package: &str,
    project: &str,
    path: Option<&'static str>,
) -> Option<FrameworkApiSnapshot> {
    store
        .get_project_snapshot(package, &binding_for(project, path))
        .unwrap()
}

fn origin_of(store: &FrameworkKnowledgeStore, project: &str, path: &str) -> Option<String> {
    store
        .get_project_source_origin(project, "core", path)
        .unwrap()
}

fn reconcile(store: &FrameworkKnowledgeStore, project: &str, path: &str, origin: &str) -> bool {
    store
        .reconcile_source_origin(project, "core", path, origin)
        .unwrap()
}

fn put_as(store: &FrameworkKnowledgeStore, project: &str, package: &str, path: &str, origin: &str) {
    store
        .store_snapshot(
            &at(package, path, origin, "1.0.0", 1_768_471_200_000.0),
            Some(project),
        )
        .unwrap();
}

#[test]
fn does_not_hand_a_project_that_never_synced_the_other_project_s_installation_round_11_13() {
    let f = fixture();
    put_as(&f.store, PROJECT_A, "core", SHARED, "local");
    let read_by_b = seen(&f.store, "core", PROJECT_B, Some(SHARED)).unwrap();
    assert_eq!(read_by_b.source_origin, "unattributed");
    assert_eq!(read_by_b.version, Value::from("1.0.0"));
    assert_eq!(project_live_source_path(&f.db, PROJECT_B, "core"), None);
    // A still reads its own installation (guard)…
    assert_eq!(
        seen(&f.store, "core", PROJECT_A, Some(SHARED))
            .unwrap()
            .source_origin,
        "local"
    );
    // …and once B syncs, it speaks for itself.
    reconcile(&f.store, PROJECT_B, SHARED, "cached");
    assert_eq!(
        seen(&f.store, "core", PROJECT_B, Some(SHARED))
            .unwrap()
            .source_origin,
        "cached"
    );
}

#[test]
fn labels_one_shared_directory_by_the_reading_project_not_by_whoever_stored_it() {
    let f = fixture();
    put_as(&f.store, PROJECT_A, "core", SHARED, "local");
    reconcile(&f.store, PROJECT_B, SHARED, "cached");

    assert_eq!(
        seen(&f.store, "core", PROJECT_A, Some(SHARED))
            .unwrap()
            .source_origin,
        "local"
    );
    assert_eq!(
        seen(&f.store, "core", PROJECT_B, Some(SHARED))
            .unwrap()
            .source_origin,
        "cached"
    );
    // …and the content really is shared.
    assert_eq!(
        version(seen(&f.store, "core", PROJECT_B, Some(SHARED))),
        Value::from("1.0.0")
    );
    assert_eq!(
        project_live_source_path(&f.db, PROJECT_A, "core").as_deref(),
        Some(SHARED)
    );
    assert_eq!(project_live_source_path(&f.db, PROJECT_B, "core"), None);
}

#[test]
fn a_project_whose_tree_moves_keeps_exactly_one_binding_for_the_package() {
    let f = fixture();
    let old = "/projects/a/Packages/Strada.Core";
    let new = "/projects/a/Submodules/Strada.Core";
    reconcile(&f.store, PROJECT_A, old, "local");
    reconcile(&f.store, PROJECT_A, new, "local");

    assert_eq!(
        project_live_source_path(&f.db, PROJECT_A, "core").as_deref(),
        Some(new)
    );
    assert_eq!(origin_of(&f.store, PROJECT_A, old), None);
}

#[test]
fn a_first_recording_is_not_a_correction_a_changed_claim_is() {
    let f = fixture();
    assert!(!reconcile(&f.store, PROJECT_A, SHARED, "cached"));
    assert!(!reconcile(&f.store, PROJECT_A, SHARED, "cached"));
    assert!(reconcile(&f.store, PROJECT_A, SHARED, "local"));
}

#[test]
fn one_project_s_reconcile_does_not_release_another_project_s_installation_pointer() {
    let f = fixture();
    put_as(&f.store, PROJECT_A, "core", SHARED, "local");
    assert_eq!(
        f.store.get_live_source_path("core").unwrap().as_deref(),
        Some(SHARED)
    );

    reconcile(&f.store, PROJECT_B, SHARED, "cached");

    // A really does install this directory: the package-wide pointer is not B's to clear.
    assert_eq!(
        f.store.get_live_source_path("core").unwrap().as_deref(),
        Some(SHARED)
    );
    assert_eq!(
        project_live_source_path(&f.db, PROJECT_A, "core").as_deref(),
        Some(SHARED)
    );
}

#[test]
fn attributes_a_pre_upgrade_database_s_origins_to_no_project_and_the_first_sync_claims_them() {
    let f = fixture();
    let db = f.dir.join("pre-r10.db");
    let legacy = open_store(&db);
    put(
        &legacy,
        &at("core", SHARED, "local", "1.0.0", 1_768_471_200_000.0),
    );
    legacy.close().unwrap();
    raw_exec(&db, "DROP TABLE framework_project_source");

    let upgraded = open_store(&db);
    // Nothing is re-extracted and nobody has to re-sync: a bound reader with no recorded
    // binding inherits the unattributed label…
    assert_eq!(
        origin_of(&upgraded, UNATTRIBUTED_PROJECT_ID, SHARED).as_deref(),
        Some("local")
    );
    assert_eq!(
        seen(&upgraded, "core", PROJECT_A, Some(SHARED))
            .unwrap()
            .source_origin,
        "local"
    );
    assert_eq!(
        project_live_source_path(&db, PROJECT_A, "core").as_deref(),
        Some(SHARED)
    );

    // …and the first project that actually syncs that source claims it.
    reconcile(&upgraded, PROJECT_B, SHARED, "cached");
    assert_eq!(origin_of(&upgraded, UNATTRIBUTED_PROJECT_ID, SHARED), None);
    assert_eq!(
        seen(&upgraded, "core", PROJECT_B, Some(SHARED))
            .unwrap()
            .source_origin,
        "cached"
    );
    // A, which never synced, no longer inherits anything.
    assert_eq!(
        seen(&upgraded, "core", PROJECT_A, Some(SHARED))
            .unwrap()
            .source_origin,
        "unattributed"
    );
    upgraded.close().unwrap();
}

#[test]
fn guard_a_writer_with_no_project_identity_records_no_project_s_installation() {
    let f = fixture();
    put(
        &f.store,
        &at("core", SHARED, "local", "1.0.0", 1_768_471_200_000.0),
    );
    assert_eq!(origin_of(&f.store, PROJECT_A, SHARED), None);
    // The package-wide view still answers, as it did before.
    assert_eq!(
        f.store.get_live_source_path("core").unwrap().as_deref(),
        Some(SHARED)
    );
}

#[test]
fn guard_a_project_with_no_source_for_the_package_is_served_a_clone_never_another_project_s_install()
 {
    let f = fixture();
    put_as(
        &f.store,
        PROJECT_A,
        "core",
        "/projects/a/Strada.Core",
        "local",
    );
    put_as(&f.store, PROJECT_A, "mcp", "/cache/mcp", "git-clone");

    assert_eq!(seen(&f.store, "core", PROJECT_B, None), None);
    assert_eq!(
        seen(&f.store, "mcp", PROJECT_B, None)
            .unwrap()
            .source_origin,
        "git-clone"
    );
}

#[test]
fn guard_dropping_the_directory_drops_every_project_s_binding_to_it() {
    let f = fixture();
    put_as(&f.store, PROJECT_A, "core", SHARED, "local");
    reconcile(&f.store, PROJECT_B, SHARED, "cached");

    f.store.delete_source("core", SHARED).unwrap();

    assert_eq!(origin_of(&f.store, PROJECT_A, SHARED), None);
    assert_eq!(origin_of(&f.store, PROJECT_B, SHARED), None);
    assert_eq!(project_live_source_path(&f.db, PROJECT_A, "core"), None);
}

// ─── Per-source snapshot identity, retention and removal ────────────────────

#[test]
fn keeps_both_sources_snapshots_when_they_share_an_extraction_millisecond() {
    let f = fixture();
    let same_moment = 1_772_366_400_000.0;
    let installed = "/projects/game/Packages/Strada.Core";
    put(
        &f.store,
        &at("core", installed, "local", "1.0.0", same_moment),
    );
    put(
        &f.store,
        &FrameworkApiSnapshot {
            file_count: 7.0,
            ..at(
                "core",
                "/cache/strada-core",
                "git-clone",
                "9.9.9",
                same_moment,
            )
        },
    );

    assert_eq!(count_snapshots(&f.db, None), 2);
    assert_eq!(
        version(latest(&f.store, "core", Some(installed))),
        Value::from("1.0.0")
    );
    assert_eq!(
        version(latest(&f.store, "core", Some("/cache/strada-core"))),
        Value::from("9.9.9")
    );
    assert_eq!(
        version(live_snapshot(&f.store, &f.db, "core")),
        Value::from("1.0.0")
    );
}

#[test]
fn guard_re_storing_the_same_source_at_the_same_millisecond_replaces_not_duplicates() {
    let f = fixture();
    let same_moment = 1_772_366_400_000.0;
    put(&f.store, &at("core", "/a", "local", "1.0.0", same_moment));
    put(&f.store, &at("core", "/a", "local", "1.0.1", same_moment));
    assert_eq!(count_snapshots(&f.db, Some("/a")), 1);
    assert_eq!(
        version(latest(&f.store, "core", Some("/a"))),
        Value::from("1.0.1")
    );
}

#[test]
fn migrates_a_database_whose_snapshots_are_keyed_by_package_extracted_at() {
    let f = fixture();
    let db = f.dir.join("legacy-pk.db");
    let source = "/projects/game/Strada.Core";
    raw_exec(&db, LEGACY_SCHEMA);
    raw_exec(
        &db,
        r#"INSERT INTO framework_snapshots VALUES ('core', 'Strada.Core', '1.0.0', 'aaa',
             '{"packageName":"Strada.Core","version":"1.0.0"}', 2000,
             '/projects/game/Strada.Core', 'local', 'csharp', 42, 1);"#,
    );

    let upgraded = open_store(&db);
    // The pre-existing row survives the migration…
    assert_eq!(
        version(latest(&upgraded, "core", Some(source))),
        Value::from("1.0.0")
    );
    // …and a second source may now share its extraction millisecond.
    put(
        &upgraded,
        &at("core", "/cache/strada-core", "git-clone", "9.9.9", 2_000.0),
    );
    assert_eq!(
        version(latest(&upgraded, "core", Some(source))),
        Value::from("1.0.0")
    );
    assert_eq!(
        version(latest(&upgraded, "core", Some("/cache/strada-core"))),
        Value::from("9.9.9")
    );
    upgraded.close().unwrap();
}

#[test]
fn prune_history_retains_each_source_s_history_so_clone_churn_cannot_evict_the_installation() {
    let f = fixture();
    let installed = "/projects/game/Strada.Core";
    put(&f.store, &at("core", installed, "local", "1.0.0", JAN_1));
    for i in 0..6 {
        let when = FEB_1 + f64::from(i) * DAY;
        put(
            &f.store,
            &at(
                "core",
                "/cache/strada-core",
                "git-clone",
                &format!("9.0.{i}"),
                when,
            ),
        );
    }

    f.store.prune_history(5.0).unwrap();

    assert_eq!(
        version(latest(&f.store, "core", Some(installed))),
        Value::from("1.0.0")
    );
    assert_eq!(
        version(live_snapshot(&f.store, &f.db, "core")),
        Value::from("1.0.0")
    );
    assert_eq!(
        version(latest(&f.store, "core", None)),
        Value::from("1.0.0")
    );
}

#[test]
fn guard_prune_history_still_trims_one_source_s_own_history_to_n() {
    let f = fixture();
    for i in 0..8 {
        let when = FEB_1 + f64::from(i) * DAY;
        put(
            &f.store,
            &at(
                "core",
                "/cache/strada-core",
                "git-clone",
                &format!("9.0.{i}"),
                when,
            ),
        );
    }
    f.store.prune_history(3.0).unwrap();
    assert_eq!(count_snapshots(&f.db, Some("/cache/strada-core")), 3);
    assert_eq!(
        version(latest(&f.store, "core", Some("/cache/strada-core"))),
        Value::from("9.0.7")
    );
}

#[test]
fn delete_source_removes_one_source_and_leaves_the_other_readable_with_no_stale_live_pointer() {
    let f = fixture();
    let installed = "/projects/game/Strada.Core";
    put(&f.store, &at("core", installed, "local", "1.0.0", JAN_1));
    put(
        &f.store,
        &at("core", "/cache/strada-core", "git-clone", "9.9.9", JAN_2),
    );

    assert_eq!(f.store.delete_source("core", installed).unwrap(), 1);
    // B survives…
    assert_eq!(
        version(latest(&f.store, "core", Some("/cache/strada-core"))),
        Value::from("9.9.9")
    );
    // …the removed source's bookkeeping is gone…
    assert_eq!(
        f.store.get_source_metadata("core", installed).unwrap(),
        None
    );
    // …and no reader follows a live pointer to a source that no longer exists.
    assert_eq!(f.store.get_live_source_path("core").unwrap(), None);
    assert_eq!(live_snapshot(&f.store, &f.db, "core"), None);
    assert_eq!(
        version(latest(&f.store, "core", None)),
        Value::from("9.9.9")
    );
}

#[test]
fn delete_source_reassigns_the_live_pointer_to_a_remaining_installed_source() {
    let f = fixture();
    let (a, b) = ("/projects/a/Strada.Core", "/projects/b/Strada.Core");
    put(&f.store, &at("core", a, "local", "1.0.0", JAN_1));
    put(&f.store, &at("core", b, "local", "2.0.0", JAN_2));
    assert_eq!(
        f.store.get_live_source_path("core").unwrap().as_deref(),
        Some(b)
    );

    f.store.delete_source("core", b).unwrap();

    assert_eq!(
        f.store.get_live_source_path("core").unwrap().as_deref(),
        Some(a)
    );
    assert_eq!(
        version(live_snapshot(&f.store, &f.db, "core")),
        Value::from("1.0.0")
    );
}

#[test]
fn dropping_a_package_clears_its_live_pointer_so_a_fallback_stored_afterwards_is_served() {
    let f = fixture();
    let path = "/projects/game/Strada.Core";
    put(&f.store, &at("core", path, "local", "1.0.0", JAN_1));

    // Dropping the package's only source is how a package is dropped here.
    assert_eq!(f.store.delete_source("core", path).unwrap(), 1);
    assert_eq!(f.store.get_live_source_path("core").unwrap(), None);
    assert!(f.store.get_source_metadata("core", path).unwrap().is_none());

    // The package comes back from a clone: default reads find it.
    put(
        &f.store,
        &at(
            "core",
            "/cache/strada-core",
            "git-clone",
            "9.9.9",
            JAN_1 + 172_800_000.0,
        ),
    );
    assert_eq!(
        version(f.store.get_latest_snapshot("core", None).unwrap()),
        Value::from("9.9.9")
    );
}

#[test]
fn delete_source_leaves_the_package_s_bookkeeping_when_another_source_remains() {
    let f = fixture();
    put(
        &f.store,
        &FrameworkApiSnapshot {
            git_hash: Value::from("aaa"),
            ..at("core", "/a", "local", "1.0.0", JAN_1)
        },
    );
    let second = FrameworkApiSnapshot {
        git_hash: Value::from("bbb"),
        ..at("core", "/b", "local", "2.0.0", JAN_2)
    };
    put(&f.store, &second);

    f.store.delete_source("core", "/a").unwrap();

    // The package-wide row now describes the source that is still there.
    let meta = f.store.get_metadata("core").unwrap().unwrap();
    assert_eq!(meta.last_version, Value::from("2.0.0"));
    assert_eq!(meta.last_git_hash, Value::from("bbb"));
    assert_eq!(
        meta.last_content_hash,
        Value::from(print_of(&second).as_str())
    );
    assert!(f.store.get_source_metadata("core", "/b").unwrap().is_some());
}
