//! `intelligence/framework/framework-knowledge.test.ts`.

#![allow(clippy::unwrap_used)]

mod framework_helpers;

use framework_helpers::*;
use sb_codeintel::intelligence::framework::framework_drift::{
    format_framework_drift_report, validate_framework_drift,
};
use sb_codeintel::intelligence::framework::framework_extractor_factory::{
    FrameworkExtractor, create_extractor,
};
use sb_codeintel::intelligence::framework::framework_knowledge_store::FrameworkKnowledgeStore;
use sb_codeintel::intelligence::framework::framework_package_configs::*;
use sb_codeintel::intelligence::framework::framework_types::*;
use sb_js::json::Value;
use sb_replay::TempDir;
use sb_sqlite::Db;

fn class(name: &str, namespace: &str, base_types: &[&str], is_abstract: bool) -> ClassInfo {
    ClassInfo {
        name: js(name),
        namespace: js(namespace),
        base_types: strings(base_types),
        is_abstract,
    }
}

fn interface(name: &str, namespace: &str, methods: &[&str]) -> InterfaceInfo {
    InterfaceInfo {
        name: js(name),
        namespace: js(namespace),
        methods: strings(methods),
    }
}

fn tool(name: &str, description: &str, keys: &[&str]) -> ToolInfo {
    ToolInfo {
        name: js(name),
        description: js(description),
        input_schema_keys: strings(keys),
    }
}

fn names(entries: &[(&str, &[&str])]) -> NameMap {
    entries.iter().map(|(k, v)| (js(k), strings(v))).collect()
}

fn make_snapshot() -> FrameworkApiSnapshot {
    FrameworkApiSnapshot {
        package_id: "core".to_owned(),
        package_name: js("Strada.Core"),
        version: Value::from("1.0.0"),
        git_hash: Value::from("abc123"),
        namespaces: strings(&["Strada.Core", "Strada.Core.ECS"]),
        base_classes: names(&[
            ("SystemBase", &["MonoBehaviour"]),
            ("JobSystemBase", &["SystemBase"]),
        ]),
        attributes: names(&[
            ("StradaSystem", &["AttributeTargets.Class"]),
            ("ExecutionOrder", &["AttributeTargets.Class"]),
        ]),
        interfaces: vec![
            interface("IComponent", "Strada.Core.ECS", &["Initialize", "Dispose"]),
            interface(
                "IPoolable",
                "Strada.Core.Pooling",
                &["OnSpawn", "OnDespawn"],
            ),
        ],
        enums: vec![EnumInfo {
            name: js("UpdatePhase"),
            namespace: js("Strada.Core"),
            values: strings(&["PreUpdate", "Update", "PostUpdate"]),
        }],
        classes: vec![
            class("SystemBase", "Strada.Core.Systems", &[], true),
            class(
                "JobSystemBase",
                "Strada.Core.Systems",
                &["SystemBase"],
                true,
            ),
            class("EntityPool", "Strada.Core.Pooling", &[], false),
        ],
        structs: vec![StructInfo {
            name: js("ComponentRef"),
            namespace: js("Strada.Core.ECS"),
            base_types: vec![],
        }],
        exported_functions: vec![],
        tools: vec![],
        resources: vec![],
        prompts: vec![],
        extracted_at: 1_774_440_000_000.0, // 2026-03-25T12:00:00Z
        source_path: "/tmp/Strada.Core".to_owned(),
        source_origin: "local".to_owned(),
        source_language: "csharp".to_owned(),
        file_count: 42.0,
    }
}

fn make_mcp_snapshot() -> FrameworkApiSnapshot {
    FrameworkApiSnapshot {
        package_id: "mcp".to_owned(),
        package_name: js("Strada.MCP"),
        version: Value::from("0.5.0"),
        git_hash: Value::from("mcp789"),
        namespaces: strings(&["tools", "resources"]),
        base_classes: vec![],
        attributes: vec![],
        interfaces: vec![],
        enums: vec![],
        classes: vec![],
        structs: vec![],
        exported_functions: vec![ExportedFunction {
            name: js("registerTools"),
            module: js("tools/index"),
            signature: js("() => void"),
        }],
        tools: vec![
            tool("strada_inspect", "Inspect entities", &["entityId"]),
            tool("strada_query", "Query ECS", &["query", "limit"]),
        ],
        resources: vec![ResourceInfo {
            name: js("entity_list"),
            uri: js("strada://entities"),
            description: js("All entities"),
        }],
        prompts: vec![PromptInfo {
            name: js("debug_entity"),
            description: js("Debug an entity by ID"),
        }],
        extracted_at: 1_774_447_200_000.0, // 2026-03-25T14:00:00Z
        source_path: "/tmp/Strada.MCP".to_owned(),
        source_origin: "local".to_owned(),
        source_language: "typescript".to_owned(),
        file_count: 15.0,
    }
}

// ─── FrameworkKnowledgeStore ────────────────────────────────────────────────

struct Fixture {
    store: FrameworkKnowledgeStore,
    db: String,
    dir: TempDir,
}

fn fixture() -> Fixture {
    let dir = TempDir::new().unwrap();
    let db = dir.join("test-framework.db");
    Fixture {
        store: open_store(&db),
        db,
        dir,
    }
}

fn put(store: &FrameworkKnowledgeStore, snapshot: &FrameworkApiSnapshot) {
    store.store_snapshot(snapshot, None).unwrap();
}

fn latest(store: &FrameworkKnowledgeStore, package: &str) -> Option<FrameworkApiSnapshot> {
    store.get_latest_snapshot(package, None).unwrap()
}

fn needs(store: &FrameworkKnowledgeStore, version: &str, hash: &str) -> bool {
    store
        .needs_sync(
            "core",
            &Value::from(version),
            &Value::from(hash),
            None,
            None,
        )
        .unwrap()
}

#[test]
fn initializes_and_creates_tables_without_throwing() {
    let f = fixture();
    let store2 = FrameworkKnowledgeStore::new(Db::spawn().unwrap(), &f.db).unwrap();
    store2.initialize().unwrap();
    store2.close().unwrap();
}

#[test]
fn store_snapshot_get_latest_snapshot_roundtrip_preserves_data() {
    let f = fixture();
    put(&f.store, &make_snapshot());

    let got = latest(&f.store, "core").unwrap();
    assert_eq!(got.package_id, "core");
    assert_eq!(got.package_name, js("Strada.Core"));
    assert_eq!(got.version, Value::from("1.0.0"));
    assert_eq!(got.git_hash, Value::from("abc123"));
    assert_eq!(got.namespaces, strings(&["Strada.Core", "Strada.Core.ECS"]));
    assert_eq!(got.file_count, 42.0);
    assert_eq!(got.source_language, "csharp");
    assert_eq!(got.source_origin, "local");
    assert_eq!(got.source_path, "/tmp/Strada.Core");
    assert_eq!(got.extracted_at, 1_774_440_000_000.0);
}

#[test]
fn roundtrip_preserves_map_fields_base_classes_attributes() {
    let f = fixture();
    put(&f.store, &make_snapshot());

    let got = latest(&f.store, "core").unwrap();
    assert_eq!(
        lookup(&got.base_classes, "SystemBase"),
        Some(&strings(&["MonoBehaviour"]))
    );
    assert_eq!(
        lookup(&got.base_classes, "JobSystemBase"),
        Some(&strings(&["SystemBase"]))
    );
    assert_eq!(
        lookup(&got.attributes, "StradaSystem"),
        Some(&strings(&["AttributeTargets.Class"]))
    );
}

#[test]
fn roundtrip_preserves_array_of_object_fields_classes_interfaces_enums_structs() {
    let f = fixture();
    put(&f.store, &make_snapshot());

    let got = latest(&f.store, "core").unwrap();
    assert_eq!(got.classes.len(), 3);
    assert_eq!(
        got.classes[0],
        class("SystemBase", "Strada.Core.Systems", &[], true)
    );
    assert_eq!(got.interfaces.len(), 2);
    assert_eq!(
        got.interfaces[0].methods,
        strings(&["Initialize", "Dispose"])
    );
    assert_eq!(got.enums.len(), 1);
    assert_eq!(
        got.enums[0].values,
        strings(&["PreUpdate", "Update", "PostUpdate"])
    );
    assert_eq!(got.structs.len(), 1);
}

#[test]
fn roundtrip_preserves_mcp_specific_fields_tools_resources_prompts() {
    let f = fixture();
    put(&f.store, &make_mcp_snapshot());

    let got = latest(&f.store, "mcp").unwrap();
    assert_eq!(got.tools.len(), 2);
    assert_eq!(got.tools[0].name, js("strada_inspect"));
    assert_eq!(got.resources.len(), 1);
    assert_eq!(got.resources[0].uri, js("strada://entities"));
    assert_eq!(got.prompts.len(), 1);
    assert_eq!(got.prompts[0].name, js("debug_entity"));
    assert_eq!(got.exported_functions.len(), 1);
}

#[test]
fn get_latest_snapshot_returns_null_for_unknown_package() {
    let f = fixture();
    assert_eq!(latest(&f.store, "core"), None);
}

fn versioned(version: &str, extracted_at: f64) -> FrameworkApiSnapshot {
    FrameworkApiSnapshot {
        version: Value::from(version),
        extracted_at,
        ..make_snapshot()
    }
}

#[test]
fn get_previous_snapshot_returns_older_snapshot_when_two_exist() {
    let f = fixture();
    put(&f.store, &versioned("0.9.0", 1_774_346_400_000.0));
    put(&f.store, &versioned("1.0.0", 1_774_432_800_000.0));

    assert_eq!(
        latest(&f.store, "core").unwrap().version,
        Value::from("1.0.0")
    );
    let previous = previous_snapshot(&f.store, &f.db, "core", None).unwrap();
    assert_eq!(previous.version, Value::from("0.9.0"));
}

#[test]
fn needs_sync_returns_true_when_no_metadata_exists() {
    let f = fixture();
    assert!(needs(&f.store, "1.0.0", "abc123"));
}

#[test]
fn needs_sync_returns_false_when_version_and_hash_match() {
    let f = fixture();
    put(&f.store, &make_snapshot());
    assert!(!needs(&f.store, "1.0.0", "abc123"));
}

#[test]
fn needs_sync_returns_true_when_git_hash_changes() {
    let f = fixture();
    put(&f.store, &make_snapshot());
    assert!(needs(&f.store, "1.0.0", "def456"));
}

#[test]
fn needs_sync_returns_true_when_version_changes() {
    let f = fixture();
    put(&f.store, &make_snapshot());
    assert!(needs(&f.store, "2.0.0", "abc123"));
}

#[test]
fn prune_history_keeps_only_n_most_recent_snapshots() {
    let f = fixture();
    for i in 0..7 {
        // 2026-03-20T12:00:00Z and the days after.
        let when = 1_774_008_000_000.0 + f64::from(i) * 86_400_000.0;
        put(&f.store, &versioned(&format!("1.0.{i}"), when));
    }

    f.store.prune_history(3.0).unwrap();

    assert_eq!(
        latest(&f.store, "core").unwrap().version,
        Value::from("1.0.6")
    );
    let previous = previous_snapshot(&f.store, &f.db, "core", None).unwrap();
    assert_eq!(previous.version, Value::from("1.0.5"));
    assert_eq!(stored_package_ids(&f.db), ["core"]);
}

#[test]
fn get_metadata_tracks_sync_count_correctly() {
    let f = fixture();
    for when in [
        1_774_353_600_000.0,
        1_774_440_000_000.0,
        1_774_526_400_000.0,
    ] {
        put(&f.store, &versioned("1.0.0", when));
    }

    let meta = f.store.get_metadata("core").unwrap().unwrap();
    assert_eq!(meta.sync_count, Value::from(3.0));
    assert_eq!(meta.last_version, Value::from("1.0.0"));
    assert_eq!(meta.last_git_hash, Value::from("abc123"));
}

#[test]
fn close_does_not_throw() {
    let f = fixture();
    let temp_store = open_store(&f.dir.join("close-test.db"));
    temp_store.close().unwrap();
}

// ─── Framework types ────────────────────────────────────────────────────────

#[test]
fn framework_schema_version_is_1() {
    assert_eq!(FRAMEWORK_SCHEMA_VERSION, 1.0);
}

#[test]
fn framework_package_id_literal_types_cover_core_modules_mcp() {
    let ids = framework_package_configs().map(|c| c.package_id);
    assert_eq!(ids, ["core", "modules", "mcp"]);
}

// ─── FrameworkDrift ─────────────────────────────────────────────────────────

fn text(t: &sb_js::JsString) -> String {
    t.to_string_lossy()
}

fn find<'a>(issues: &'a [DriftIssue], category: &str) -> &'a DriftIssue {
    issues.iter().find(|i| i.category == category).unwrap()
}

#[test]
fn first_sync_no_previous_returns_zero_drift_score() {
    let report = validate_framework_drift("core", &make_snapshot(), None);

    assert_eq!(report.drift_score, 0.0);
    assert_eq!(report.total_issues, 0);
    assert!(report.errors.is_empty());
    assert!(report.warnings.is_empty());
    assert!(report.infos.is_empty());
    assert_eq!(report.previous_version, Value::Null);
    assert_eq!(report.current_version, Value::from("1.0.0"));
}

#[test]
fn first_sync_changelog_lists_all_current_items_as_added() {
    let report = validate_framework_drift("core", &make_snapshot(), None);
    let c = &report.changelog;

    assert_eq!(
        c.added_namespaces,
        strings(&["Strada.Core", "Strada.Core.ECS"])
    );
    assert!(c.removed_namespaces.is_empty());
    assert_eq!(
        c.added_classes,
        strings(&["SystemBase", "JobSystemBase", "EntityPool"])
    );
    assert!(c.removed_classes.is_empty());
    assert_eq!(c.added_interfaces, strings(&["IComponent", "IPoolable"]));
    assert!(c.removed_interfaces.is_empty());
}

#[test]
fn namespace_removal_creates_warning() {
    let prev = FrameworkApiSnapshot {
        namespaces: strings(&["Strada.Core", "Strada.Core.ECS", "Strada.Core.Legacy"]),
        ..make_snapshot()
    };
    let curr = make_snapshot();

    let report = validate_framework_drift("core", &curr, Some(&prev));

    assert!(!report.warnings.is_empty());
    let warning = find(&report.warnings, "namespace");
    assert!(text(&warning.message).contains("Strada.Core.Legacy"));
    assert_eq!(warning.severity, "warning");
}

#[test]
fn class_removal_creates_error_breaking_change() {
    let base = class("SystemBase", "Strada.Core.Systems", &[], true);
    let prev = FrameworkApiSnapshot {
        classes: vec![
            base.clone(),
            class("OldSystem", "Strada.Core.Systems", &[], false),
        ],
        ..make_snapshot()
    };
    let curr = FrameworkApiSnapshot {
        classes: vec![base],
        ..make_snapshot()
    };

    let report = validate_framework_drift("core", &curr, Some(&prev));

    assert!(!report.errors.is_empty());
    let error = find(&report.errors, "class");
    assert!(text(&error.message).contains("OldSystem"));
    assert_eq!(error.severity, "error");
}

#[test]
fn interface_removal_creates_error_breaking_change() {
    let component = interface("IComponent", "Strada.Core.ECS", &[]);
    let prev = FrameworkApiSnapshot {
        interfaces: vec![
            component.clone(),
            interface("IDisposable", "Strada.Core", &["Dispose"]),
        ],
        ..make_snapshot()
    };
    let curr = FrameworkApiSnapshot {
        interfaces: vec![component],
        ..make_snapshot()
    };

    let report = validate_framework_drift("core", &curr, Some(&prev));

    assert!(!report.errors.is_empty());
    let error = find(&report.errors, "interface");
    assert!(text(&error.message).contains("IDisposable"));
}

#[test]
fn mcp_tool_removal_creates_error_when_package_id_is_mcp() {
    let inspect = tool("strada_inspect", "Inspect", &["id"]);
    let prev = FrameworkApiSnapshot {
        tools: vec![
            inspect.clone(),
            tool("strada_deploy", "Deploy", &["target"]),
        ],
        ..make_mcp_snapshot()
    };
    let curr = FrameworkApiSnapshot {
        tools: vec![inspect],
        ..make_mcp_snapshot()
    };

    let report = validate_framework_drift("mcp", &curr, Some(&prev));

    assert!(!report.errors.is_empty());
    let error = find(&report.errors, "mcp_tool");
    assert!(text(&error.message).contains("strada_deploy"));
}

#[test]
fn attribute_removal_creates_warning_for_csharp_packages() {
    // As the extractor shapes it: each class mapped to the attributes it carries.
    let prev = FrameworkApiSnapshot {
        attributes: names(&[
            ("MovementSystem", &["StradaSystem"]),
            ("LegacyApi", &["Deprecated"]),
        ]),
        ..make_snapshot()
    };
    let curr = FrameworkApiSnapshot {
        attributes: names(&[("MovementSystem", &["StradaSystem"])]),
        ..make_snapshot()
    };

    let report = validate_framework_drift("core", &curr, Some(&prev));

    assert!(!report.warnings.is_empty());
    let warning = find(&report.warnings, "attribute");
    assert!(text(&warning.message).contains("Deprecated"));
}

#[test]
fn added_items_create_info_level_issues() {
    let base = class("SystemBase", "Strada.Core.Systems", &[], true);
    let component = interface("IComponent", "Strada.Core.ECS", &[]);
    let prev = FrameworkApiSnapshot {
        namespaces: strings(&["Strada.Core"]),
        classes: vec![base.clone()],
        interfaces: vec![component.clone()],
        ..make_snapshot()
    };
    let curr = FrameworkApiSnapshot {
        namespaces: strings(&["Strada.Core", "Strada.Core.NewModule"]),
        classes: vec![
            base,
            class("NewSystem", "Strada.Core.NewModule", &[], false),
        ],
        interfaces: vec![
            component,
            interface("ISerializable", "Strada.Core", &["Serialize"]),
        ],
        ..make_snapshot()
    };

    let report = validate_framework_drift("core", &curr, Some(&prev));

    assert!(report.infos.len() >= 3);
    let categories: Vec<&str> = report.infos.iter().map(|i| i.category).collect();
    assert!(categories.contains(&"namespace"));
    assert!(categories.contains(&"class"));
    assert!(categories.contains(&"interface"));
    for info in &report.infos {
        assert_eq!(info.severity, "info");
    }
}

#[test]
fn drift_score_calculation_errors_10_warnings_3_infos_1() {
    let base = class("SystemBase", "Strada.Core", &[], true);
    let prev = FrameworkApiSnapshot {
        namespaces: strings(&["Strada.Core", "Strada.Core.Old"]),
        classes: vec![
            base.clone(),
            class("RemovedClass", "Strada.Core", &[], false),
        ],
        interfaces: vec![],
        ..make_snapshot()
    };
    let curr = FrameworkApiSnapshot {
        namespaces: strings(&["Strada.Core", "Strada.Core.New"]),
        classes: vec![base],
        interfaces: vec![],
        ..make_snapshot()
    };

    let report = validate_framework_drift("core", &curr, Some(&prev));

    // 1 error * 10 + 1 warning * 3 + 1 info * 1
    assert_eq!(report.drift_score, 14.0);
}

#[test]
fn drift_score_is_capped_at_100() {
    let prev = FrameworkApiSnapshot {
        classes: (0..15)
            .map(|i| class(&format!("Class{i}"), "Strada.Core", &[], false))
            .collect(),
        interfaces: vec![],
        ..make_snapshot()
    };
    let curr = FrameworkApiSnapshot {
        classes: vec![],
        interfaces: vec![],
        ..make_snapshot()
    };

    let report = validate_framework_drift("core", &curr, Some(&prev));

    assert_eq!(report.drift_score, 100.0);
}

#[test]
fn produces_readable_output_with_correct_sections() {
    let base = class("SystemBase", "Strada.Core", &[], true);
    let prev = FrameworkApiSnapshot {
        namespaces: strings(&["Strada.Core", "Strada.Core.Old"]),
        classes: vec![
            base.clone(),
            class("RemovedClass", "Strada.Core", &[], false),
        ],
        interfaces: vec![],
        ..make_snapshot()
    };
    let curr = FrameworkApiSnapshot {
        version: Value::from("2.0.0"),
        namespaces: strings(&["Strada.Core", "Strada.Core.New"]),
        classes: vec![base, class("AddedClass", "Strada.Core", &[], false)],
        interfaces: vec![],
        ..make_snapshot()
    };

    let report = validate_framework_drift("core", &curr, Some(&prev));
    let output = text(&format_framework_drift_report(&report).unwrap());

    for expected in [
        "Framework Drift Report: core",
        "1.0.0",
        "2.0.0",
        "Drift Score:",
        "Total Issues:",
        "ERRORS:",
        "RemovedClass",
        "WARNINGS:",
        "Added classes: AddedClass",
        "Removed classes: RemovedClass",
    ] {
        assert!(output.contains(expected), "{expected}: {output}");
    }
}

#[test]
fn labels_good_for_low_drift_scores() {
    let report = validate_framework_drift("core", &make_snapshot(), None);
    let output = text(&format_framework_drift_report(&report).unwrap());

    assert!(output.contains("GOOD"));
}

// ─── FrameworkExtractor factory ─────────────────────────────────────────────

#[test]
fn stamps_the_origin_the_caller_names_not_local_regardless() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.join("Thing.cs"),
        "namespace Strada.Core { public class Thing { } }",
    )
    .unwrap();
    let path = dir.path();

    sb_rt::run(async move {
        let origin_of = |origin: &str| {
            let (path, origin) = (path.clone(), origin.to_owned());
            async move {
                let extractor = create_extractor(path, core_package_config(), origin).await;
                extractor.extract().await.unwrap().source_origin
            }
        };
        assert_eq!(origin_of("git-clone").await, "git-clone");
        assert_eq!(origin_of("cached").await, "cached");
        // Guard: the project's own source. The original's default argument is "local".
        assert_eq!(origin_of("local").await, "local");
    })
    .unwrap();
}

fn extractor_for(path: &'static str, config: FrameworkPackageConfig) -> &'static str {
    sb_rt::run(async move {
        match create_extractor(path.to_owned(), config, "local".to_owned()).await {
            FrameworkExtractor::CSharp(_) => "CSharpFrameworkExtractor",
            FrameworkExtractor::Mcp(_) => "MCPFrameworkExtractor",
        }
    })
    .unwrap()
}

#[test]
fn returns_csharp_framework_extractor_for_csharp_language() {
    assert_eq!(
        extractor_for("/tmp/Strada.Core", core_package_config()),
        "CSharpFrameworkExtractor"
    );
}

#[test]
fn returns_mcp_framework_extractor_for_typescript_language() {
    assert_eq!(
        extractor_for("/tmp/Strada.MCP", mcp_package_config()),
        "MCPFrameworkExtractor"
    );
}

// ─── Package configs ────────────────────────────────────────────────────────

fn config_of(package_id: &str) -> FrameworkPackageConfig {
    framework_package_config(package_id).unwrap()
}

#[test]
fn has_3_entries_core_modules_mcp() {
    assert_eq!(framework_package_configs().len(), 3);
    for id in ["core", "modules", "mcp"] {
        assert!(framework_package_config(id).is_some(), "{id}");
    }
}

#[test]
fn core_config_has_csharp_language_and_cs_glob() {
    let core = config_of("core");
    assert_eq!(core.source_language, "csharp");
    assert_eq!(core.file_glob, "**/*.cs");
    assert_eq!(core.package_id, "core");
    assert_eq!(core.display_name, "Strada.Core");
}

#[test]
fn modules_config_has_csharp_language_and_cs_glob() {
    let modules = config_of("modules");
    assert_eq!(modules.source_language, "csharp");
    assert_eq!(modules.file_glob, "**/*.cs");
    assert_eq!(modules.package_id, "modules");
    assert_eq!(modules.display_name, "Strada.Modules");
}

#[test]
fn mcp_config_has_typescript_language_and_src_ts_glob() {
    let mcp = config_of("mcp");
    assert_eq!(mcp.source_language, "typescript");
    assert_eq!(mcp.file_glob, "src/**/*.ts");
    assert_eq!(mcp.package_id, "mcp");
    assert_eq!(mcp.display_name, "Strada.MCP");
}

#[test]
fn all_configs_have_non_empty_repo_url() {
    for config in framework_package_configs() {
        assert!(!config.repo_url.is_empty());
    }
}

#[test]
fn all_configs_have_ignore_globs_arrays() {
    for config in framework_package_configs() {
        assert!(!config.ignore_globs.is_empty());
    }
}

#[test]
fn exported_individual_configs_match_map_entries() {
    assert_eq!(config_of("core"), core_package_config());
    assert_eq!(config_of("modules"), modules_package_config());
    assert_eq!(config_of("mcp"), mcp_package_config());
}
