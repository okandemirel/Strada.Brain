//! `vault-graph-explore-tool.test.ts`, `vault-init-tool.test.ts`, `vault-sync-tool.test.ts` and
//! `vault-id-resolution.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod w6t2_vault_support;

use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
use sb_js::json::{Value, parse};
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_rt::{run, start, yield_now};
use sb_tools::agents::tools::vault_not_found::vault_not_found;
use w6t2_vault_support::*;

/// One call over fake vaults whose project is `/project`.
fn call(tool: &'static str, specs: Vec<Value>, input: &'static str) -> (ToolExecutionResult, Log) {
    let log = Log::default();
    let seen = log.clone();
    let result = run(async move {
        let registry = registry_of(&specs, &log);
        let context = context_of(&registry, "/project", None);
        execute(tool, &registry, input, context).await
    })
    .unwrap();
    (result, seen)
}

fn graph_vault(id: &str, hits: &str, canvas: &str) -> Value {
    spec(
        id,
        "unity-project",
        "/project",
        &format!(r#""query":{{"hits":[{hits}]}},"canvas":{{"value":{canvas}}}"#),
    )
}

const EMPTY_CANVAS: &str = r#"{"nodes":[],"edges":[]}"#;

#[test]
fn returns_subgraph_when_hits_match_canvas_nodes() {
    let vault = graph_vault(
        "v1",
        r#"{"path":"Player.cs","startLine":1,"endLine":10,"content":"class Player {}"}"#,
        r#"{"nodes":[{"id":"n1","file":"Player.cs"},{"id":"n2","file":"Controller.cs"},{"id":"n3","file":"Enemy.cs"}],
            "edges":[{"id":"e1","fromNode":"n1","toNode":"n2"},{"id":"e2","fromNode":"n2","toNode":"n3"}]}"#,
    );
    let (result, _) = call("vault_graph_explore", vec![vault], r#"{"query":"Player"}"#);
    let data = parse(&content(&result)).unwrap();
    let results = items(&data, "results");
    assert_eq!(results.len(), 1);
    let first = results.first().unwrap();
    assert!(items(first, "seedNodes").contains(&text("n1")));
    assert_eq!(items(first, "nodes").len(), 2);
    assert_eq!(items(first, "edges").len(), 1);
}

#[test]
fn returns_no_graph_context_when_canvas_is_empty() {
    let vault = graph_vault("v1", r#"{"path":"a.cs","content":""}"#, EMPTY_CANVAS);
    let (result, _) = call("vault_graph_explore", vec![vault], r#"{"query":"a"}"#);
    assert!(content(&result).contains("no graph context found"));
}

#[test]
fn returns_error_when_no_vaults_registered() {
    let (result, _) = call("vault_graph_explore", Vec::new(), r#"{"query":"test"}"#);
    assert!(is_error(&result));
    assert!(content(&result).contains("no vaults registered"));
}

#[test]
fn scopes_to_explicit_vault_id() {
    let (result, log) = call(
        "vault_graph_explore",
        vec![
            graph_vault("v1", "", EMPTY_CANVAS),
            graph_vault("v2", "", EMPTY_CANVAS),
        ],
        r#"{"query":"x","vaultId":"v2"}"#,
    );
    assert!(content(&result).contains("no graph context found"));
    assert_eq!(called(&log, "query"), ["v2"]);
}

#[test]
fn reports_indexing_while_the_walk_runs_and_ready_once_it_finishes() {
    run(async {
        let log = Log::default();
        let cwd = std::env::current_dir().unwrap();
        let vault = spec(
            "generic:abc12345",
            "unity-project",
            &cwd.to_string_lossy(),
            r#""init":{"delay":6}"#,
        );
        let registry = registry_of(&[vault], &log);
        let running = {
            let registry = registry.clone();
            start(async move {
                let context = context_of(&registry, "/project", None);
                execute(
                    "vault_init",
                    &registry,
                    r#"{"vaultId":"generic:abc12345"}"#,
                    context,
                )
                .await
            })
        };
        yield_now().await;
        let status = |registry: &VaultRegistry| {
            registry
                .init_state("generic:abc12345")
                .map(|state| state.status.as_str())
        };
        assert_eq!(status(&registry), Some("indexing"));

        let result = running.await;
        assert!(!is_error(&result));
        assert_eq!(status(&registry), Some("ready"));
    })
    .unwrap();
}

fn sync_meta() -> (String, String, sb_js::json::Object) {
    let tool = tool("vault_sync", &VaultRegistry::new());
    (tool.name(), tool.description(), tool.input_schema())
}

#[test]
fn has_name_vault_sync() {
    assert_eq!(sync_meta().0, "vault_sync");
}

#[test]
fn has_a_non_empty_description() {
    assert!(!sync_meta().1.is_empty());
}

#[test]
fn input_schema_type_is_object() {
    assert_eq!(sync_meta().2.get("type"), Some(&text("object")));
}

#[test]
fn input_schema_properties_includes_vault_id() {
    let schema = Value::Object(sync_meta().2);
    assert!(get(get(&schema, "properties").unwrap(), "vaultId").is_some());
}

#[test]
fn input_schema_requires_vault_id() {
    let schema = Value::Object(sync_meta().2);
    assert!(items(&schema, "required").contains(&text("vaultId")));
}

fn synced(id: &str, how: &str) -> Value {
    spec(id, "unity-project", "/project", &format!(r#""sync":{how}"#))
}

#[test]
fn returns_is_error_true_when_vault_id_is_missing_from_input() {
    let (result, _) = call("vault_sync", Vec::new(), "{}");
    assert!(is_error(&result));
    assert!(content(&result).contains("vaultId"));
}

#[test]
fn returns_is_error_true_when_the_vault_is_not_found_in_the_registry() {
    let (result, _) = call("vault_sync", Vec::new(), r#"{"vaultId":"unknown-vault"}"#);
    assert!(is_error(&result));
    assert!(content(&result).contains("not found"));
}

#[test]
fn calls_vault_sync_and_returns_a_success_message_with_changed_count_and_duration() {
    let (result, _) = call(
        "vault_sync",
        vec![synced("my-vault", r#"{"changed":3,"durationMs":42}"#)],
        r#"{"vaultId":"my-vault"}"#,
    );
    assert_eq!(result.is_error, None);
    for wanted in ["my-vault", "3", "42"] {
        assert!(content(&result).contains(wanted));
    }
}

#[test]
fn names_the_paths_whose_reindex_failed_and_returns_is_error() {
    let (result, _) = call(
        "vault_sync",
        vec![synced(
            "my-vault",
            r#"{"changed":1,"failed":2,"durationMs":9}"#,
        )],
        r#"{"vaultId":"my-vault"}"#,
    );
    assert!(is_error(&result));
    assert!(content(&result).contains("2 path(s) failed to reindex"));
    assert!(content(&result).contains("1 file(s) reindexed"));
}

#[test]
fn passes_the_vault_id_to_the_registry_resolver() {
    let (_, log) = call(
        "vault_sync",
        vec![
            synced("other-id", r#"{"changed":0,"durationMs":5}"#),
            synced("specific-id", r#"{"changed":0,"durationMs":5}"#),
        ],
        r#"{"vaultId":"specific-id"}"#,
    );
    assert_eq!(called(&log, "sync"), ["specific-id"]);
}

#[test]
fn returns_is_error_true_when_vault_id_is_undefined_coerced_from_input() {
    run(async {
        let registry = VaultRegistry::new();
        let tool = tool("vault_sync", &registry);
        let mut input = obj("{}");
        input.insert("vaultId", Value::Undefined);
        let result = tool
            .execute(input, context_of(&registry, "/project", None))
            .await
            .unwrap();
        assert!(is_error(&result));
    })
    .unwrap();
}

// -- vault-id-resolution.test.ts ------------------------------------------

/// What `resolve(requested)` finds among vaults given as `(id, kind, name)`.
fn resolved(vaults: &[(&str, &str, Option<&str>)], requested: &str) -> Option<String> {
    let log = Log::default();
    let registry = VaultRegistry::new();
    for (id, kind, name) in vaults {
        let root = format!("/roots/{id}");
        registry
            .register(
                FakeVault::new(spec(id, kind, &root, ""), root.clone(), &log),
                *name,
            )
            .unwrap();
    }
    registry.resolve_requested(requested).map(|v| v.id())
}

#[test]
fn accepts_the_kind_when_it_names_exactly_one_vault() {
    let vaults = [
        ("self:strada-brain", "self", None),
        ("unity-project:9b4e2c10", "unity-project", None),
    ];
    assert_eq!(
        resolved(&vaults, "self").as_deref(),
        Some("self:strada-brain")
    );
}

#[test]
fn accepts_the_kind_even_when_the_id_is_prefixed_differently() {
    let vaults = [("unity:ab12cd34", "unity-project", None)];
    for wanted in ["unity-project", "unity"] {
        assert_eq!(resolved(&vaults, wanted).as_deref(), Some("unity:ab12cd34"));
    }
}

#[test]
fn accepts_an_id_prefix() {
    let vaults = [("obsidian:3f2a1b9c", "obsidian", None)];
    assert_eq!(
        resolved(&vaults, "obsidian").as_deref(),
        Some("obsidian:3f2a1b9c")
    );
}

#[test]
fn keeps_the_exact_id_ahead_of_a_kind_that_would_also_match() {
    let vaults = [
        ("self", "unity-project", None),
        ("self:strada-brain", "self", None),
    ];
    assert_eq!(resolved(&vaults, "self").as_deref(), Some("self"));
}

#[test]
fn refuses_to_guess_between_two_vaults_of_the_same_kind() {
    let vaults = [
        ("knowledge:a", "knowledge", None),
        ("knowledge:b", "knowledge", None),
    ];
    assert_eq!(resolved(&vaults, "knowledge"), None);
}

#[test]
fn accepts_the_name_a_vault_was_registered_under_when_only_one_vault_has_it() {
    let mut vaults = vec![
        ("generic:1a2b3c4d", "unity-project", Some("Strada.Modules")),
        ("generic:5e6f7a8b", "unity-project", Some("Strada.Core")),
    ];
    assert_eq!(
        resolved(&vaults, "Strada.Modules").as_deref(),
        Some("generic:1a2b3c4d")
    );
    assert_eq!(
        resolved(&vaults, "strada.core").as_deref(),
        Some("generic:5e6f7a8b")
    );
    vaults.push(("generic:9c0d1e2f", "unity-project", Some("Strada.Core")));
    assert_eq!(resolved(&vaults, "Strada.Core"), None);
}

#[test]
fn still_misses_when_nothing_resembles_the_request() {
    let vaults = [("self:strada-brain", "self", None)];
    assert_eq!(resolved(&vaults, "nonesuch"), None);
}

#[test]
fn names_the_ids_that_would_have_worked() {
    let ids = [
        "self:strada-brain".to_owned(),
        "unity-project:9b4e2c10".to_owned(),
    ];
    assert_eq!(
        vault_not_found(&"self".into(), &ids).to_string_lossy(),
        "vault not found: self — registered: self:strada-brain, unity-project:9b4e2c10"
    );
}

#[test]
fn says_so_plainly_when_there_is_nothing_to_offer() {
    assert_eq!(
        vault_not_found(&"self".into(), &[]).to_string_lossy(),
        "vault not found: self (none registered)"
    );
}

/// The tools that take a `vaultId`, which the original's two cases read the sources of.
const TOOLS: [&str; 6] = [
    "vault_sync",
    "vault_init",
    "vault_status",
    "vault_search",
    "vault_write_note",
    "vault_graph_explore",
];

/// Each tool over one project vault `unity:ab12cd34`, asked for `vault_id`.
fn asked(vault_id: &str, check: impl Fn(&str, ToolExecutionResult)) {
    for name in TOOLS {
        let input =
            format!(r#"{{"vaultId":"{vault_id}","query":"spawn","path":"a.md","content":"x"}}"#);
        let result = run(async move {
            let log = Log::default();
            let vault = spec(
                "unity:ab12cd34",
                "unity-project",
                "/project",
                r#""sync":{"changed":0,"durationMs":0},"stats":{},"init":{},"write":{"err":"kept off the disk"}"#,
            );
            let registry = registry_of(&[vault], &log);
            let context = context_of(&registry, "/project", None);
            execute(name, &registry, &input, context).await
        })
        .unwrap();
        check(name, result);
    }
}

#[test]
fn resolves_the_id_rather_than_demanding_an_exact_match() {
    asked("unity", |name, result| {
        assert!(!content(&result).contains("vault not found"), "{name}");
    });
}

#[test]
fn every_vault_tool_names_the_ids_that_would_have_worked() {
    asked("nope", |name, result| {
        assert!(
            content(&result).contains("vault not found: nope — registered: unity:ab12cd34"),
            "{name}: {}",
            content(&result)
        );
    });
}
