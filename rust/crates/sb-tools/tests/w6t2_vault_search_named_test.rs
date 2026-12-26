//! `vault-search-tool.test.ts` and the two cases of `vault-search-lease.test.ts` that are of the
//! tool.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod w6t2_vault_support;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
use sb_js::json::Value;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_rt::{Task, run, set_immediate, start};
use w6t2_vault_support::*;

fn vault(id: &str, kind: &str) -> Value {
    spec(id, kind, "/project", r#""query":{}"#)
}

async fn search(registry: &VaultRegistry, input: &str) -> ToolExecutionResult {
    let context = context_of(registry, "/project", None);
    execute("vault_search", registry, input, context).await
}

/// The vaults in a registry of their own, one search, and what was queried.
fn searched(specs: Vec<Value>, input: &'static str) -> (ToolExecutionResult, Vec<String>) {
    run(async move {
        let log = Log::default();
        let registry = registry_of(&specs, &log);
        let result = search(&registry, input).await;
        (result, called(&log, "query"))
    })
    .unwrap()
}

const FOO: &str = r#"{"query":"how does foo work"}"#;

#[test]
fn targets_both_the_project_code_vault_and_a_registered_knowledge_vault_by_default() {
    let (result, queried) = searched(
        vec![
            vault("project", "unity-project"),
            vault("dev-knowledge", "knowledge"),
        ],
        FOO,
    );
    assert_eq!(queried, ["project", "dev-knowledge"]);
    assert!(content(&result).contains("project"));
    assert!(content(&result).contains("dev-knowledge"));
}

#[test]
fn targets_only_the_project_vault_when_no_knowledge_vault_is_registered_regression_guard() {
    let (_, queried) = searched(
        vec![vault("project", "unity-project"), vault("self", "self")],
        FOO,
    );
    assert_eq!(queried, ["project"]);
}

#[test]
fn does_not_search_the_project_vault_twice_when_it_is_itself_a_knowledge_vault_dedupe() {
    let (result, queried) = searched(vec![vault("project", "knowledge")], FOO);
    assert_eq!(queried, ["project"]);
    assert_eq!(content(&result).matches("project").count(), 1);
}

#[test]
fn excludes_a_knowledge_vault_rooted_outside_the_project_sec_h2_scoping() {
    let foreign = spec(
        "other-knowledge",
        "knowledge",
        "/other-project/.strada/knowledge",
        r#""query":{}"#,
    );
    let (_, queried) = searched(vec![vault("project", "unity-project"), foreign], FOO);
    assert_eq!(queried, ["project"]);
}

#[test]
fn still_honours_an_explicit_vault_id_broadening_only_affects_the_default() {
    let (_, queried) = searched(
        vec![
            vault("project", "unity-project"),
            vault("dev-knowledge", "knowledge"),
        ],
        r#"{"query":"how does foo work","vaultId":"dev-knowledge"}"#,
    );
    assert_eq!(queried, ["dev-knowledge"]);
}

#[cfg(unix)]
#[test]
fn keeps_the_project_knowledge_vault_when_the_project_path_is_spelled_through_a_symlink() {
    let (_dir, places) = places();
    let real = format!("{}/real-project", places.base);
    let link = format!("{}/linked-project", places.base);
    std::fs::create_dir_all(format!("{real}/.strada/knowledge")).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let specs = vec![
        spec("project", "unity-project", &real, r#""query":{}"#),
        spec(
            "dev-knowledge",
            "knowledge",
            &format!("{real}/.strada/knowledge"),
            r#""query":{}"#,
        ),
    ];
    run(async move {
        let log = Log::default();
        let registry = registry_of(&specs, &log);
        let context = context_of(&registry, &link, None);
        execute("vault_search", &registry, FOO, context).await;
        assert!(called(&log, "query").contains(&"dev-knowledge".to_owned()));
    })
    .unwrap();
}

fn rejecting(id: &str, reason: &str, kind: &str) -> Value {
    spec(
        id,
        kind,
        "/project",
        &format!(r#""query":{{"err":"{reason}"}}"#),
    )
}

fn hitting(id: &str) -> Value {
    spec(
        id,
        "knowledge",
        "/project",
        r#""query":{"hits":[{"path":"notes/dash.md","startLine":1,"endLine":3,"content":"dash notes","fts":2.1,"rrf":0.016}]}"#,
    )
}

const DASH: &str = r#"{"query":"PlayerController dash"}"#;

#[test]
fn does_not_list_a_vault_that_threw_as_searched_and_names_the_failure() {
    let (result, _) = searched(
        vec![
            rejecting(
                "project",
                "SQLITE_BUSY: database is locked",
                "unity-project",
            ),
            vault("dev-knowledge", "knowledge"),
        ],
        DASH,
    );
    let shown = content(&result);
    assert!(shown.contains("across [dev-knowledge]"));
    assert!(!shown.contains("across [project, dev-knowledge]"));
    assert!(shown.contains("project: SQLITE_BUSY: database is locked"));
    assert!(shown.contains("not searched"));
}

#[test]
fn is_an_error_not_no_hits_when_every_target_vault_rejected_the_query() {
    let (result, _) = searched(
        vec![
            rejecting("project", "empty_query", "unity-project"),
            rejecting("dev-knowledge", "empty_query", "knowledge"),
        ],
        r#"{"query":"()"}"#,
    );
    let shown = content(&result);
    assert!(is_error(&result));
    assert!(!shown.contains("no vault hits"));
    assert!(shown.contains("project: empty_query"));
    assert!(shown.contains("dev-knowledge: empty_query"));
}

#[test]
fn reports_the_failed_vault_next_to_the_surviving_hits() {
    let (result, _) = searched(
        vec![
            rejecting("project", "store closed", "unity-project"),
            hitting("dev-knowledge"),
        ],
        DASH,
    );
    let shown = content(&result);
    assert!(shown.contains("1 hit(s)"));
    assert!(shown.contains("searched=[dev-knowledge]"));
    assert!(shown.contains("failed=[project: store closed]"));
}

fn scored(scores: &str) -> Vec<Value> {
    vec![spec(
        "project",
        "unity-project",
        "/project",
        &format!(
            r#""query":{{"hits":[{{"path":"Assets/EntitySpawnSystem.cs","startLine":1,"endLine":9,"content":"class EntitySpawnSystem {{}}",{scores}}}]}}"#
        ),
    )]
}

#[test]
fn says_the_semantic_channel_is_unavailable_instead_of_reporting_an_empty_index() {
    let specs = scored(r#""fts":3.2,"rrf":0.016"#);
    let (semantic, _) = searched(
        specs.clone(),
        r#"{"query":"entity spawn system","mode":"semantic"}"#,
    );
    let (hybrid, _) = searched(specs, r#"{"query":"entity spawn system","mode":"hybrid"}"#);
    assert!(content(&semantic).contains("semantic retrieval unavailable"));
    assert!(!content(&semantic).contains("no vault hits"));
    assert!(content(&semantic).contains("mode='hybrid'"));
    assert!(content(&hybrid).contains("1 hit(s)"));
}

#[test]
fn still_returns_semantic_hits_when_a_vault_does_score_them() {
    let (result, _) = searched(
        scored(r#""hnsw":0.91,"rrf":0.016"#),
        r#"{"query":"entity spawn system","mode":"semantic"}"#,
    );
    assert!(content(&result).contains("1 hit(s)"));
    assert!(content(&result).contains("source=semantic"));
}

#[test]
fn queries_exactly_the_project_vault() {
    let self_vault = spec("self:strada-brain", "self", "/elsewhere", r#""query":{}"#);
    let (result, queried) = searched(
        vec![self_vault, vault("unity:7d3e0b91", "unity-project")],
        r#"{"query":"GameBootstrapper","vaultId":"project"}"#,
    );
    assert!(!is_error(&result));
    assert_eq!(queried, ["unity:7d3e0b91"]);
}

fn budgeted(id: &str, kind: &str, hits: &[(&str, f64, f64)]) -> Value {
    let hits: Vec<String> = hits
        .iter()
        .map(|(path, rrf, tokens)| {
            format!(
                r#"{{"path":"{path}","startLine":1,"endLine":5,"content":"content of {path}","tokenCount":{tokens},"fts":1,"rrf":{rrf}}}"#
            )
        })
        .collect();
    spec(
        id,
        kind,
        "/project",
        &format!(r#""query":{{"hits":[{}]}}"#, hits.join(",")),
    )
}

const SPAWN: &str = r#"{"query":"spawn system","budgetTokens":100}"#;
const CODE_HITS: &[(&str, f64, f64)] = &[("Assets/A.cs", 0.9, 60.0), ("Assets/B.cs", 0.5, 40.0)];

#[test]
fn keeps_the_merged_hits_within_one_budget_best_scored_first() {
    let (result, _) = searched(
        vec![
            budgeted("project", "unity-project", CODE_HITS),
            budgeted(
                "dev-knowledge",
                "knowledge",
                &[("notes/c.md", 0.8, 60.0), ("notes/d.md", 0.4, 40.0)],
            ),
        ],
        SPAWN,
    );
    let shown = content(&result);
    for wanted in ["2 hit(s)", "Assets/A.cs", "Assets/B.cs", "(truncated)"] {
        assert!(shown.contains(wanted), "{wanted}: {shown}");
    }
    assert!(!shown.contains("notes/c.md"));
    assert!(!shown.contains("notes/d.md"));
}

#[test]
fn packs_by_the_chunks_own_token_counts_so_one_vault_within_budget_keeps_every_hit_it_returned() {
    let (result, _) = searched(vec![budgeted("project", "unity-project", CODE_HITS)], SPAWN);
    assert!(content(&result).contains("2 hit(s)"));
    assert!(!content(&result).contains("(truncated)"));
}

#[test]
fn leaves_the_merged_list_alone_without_a_budget() {
    let (result, _) = searched(
        vec![
            budgeted("project", "unity-project", &[("Assets/A.cs", 0.9, 60.0)]),
            budgeted("dev-knowledge", "knowledge", &[("notes/c.md", 0.8, 60.0)]),
        ],
        r#"{"query":"spawn system"}"#,
    );
    assert!(content(&result).contains("2 hit(s)"));
    assert!(!content(&result).contains("(truncated)"));
}

/// A registry whose one vault is still indexing, and the task that ends the index.
fn indexing(methods: &str) -> (VaultRegistry, Task<Result<(), AppError>>) {
    let log = Log::default();
    let registry = registry_of(
        &[spec("unity:7d3e0b91", "unity-project", "/project", methods)],
        &log,
    );
    let init = Task::pending();
    let vault = registry.get("unity:7d3e0b91").unwrap();
    registry.track_init(&vault, init.clone());
    (registry, init)
}

const NOTE: &str = "indexing in progress for [unity:7d3e0b91] — results may be partial";
const BOOT: &str = r#"{"query":"GameBootstrapper"}"#;

#[test]
fn says_results_may_be_partial_while_the_queried_vault_is_indexing_and_stops_once_it_is_ready() {
    run(async {
        let (registry, init) = indexing(r#""query":{}"#);
        let during = search(&registry, BOOT).await;
        assert!(content(&during).contains("no vault hits"));
        assert!(content(&during).contains(NOTE));

        init.settle(Ok(()));
        start(set_immediate()).await;

        let after = search(&registry, BOOT).await;
        assert!(content(&after).contains("no vault hits"));
        assert!(!content(&after).contains("indexing in progress"));
    })
    .unwrap();
}

#[test]
fn carries_the_note_next_to_the_hits_it_did_find() {
    run(async {
        let (registry, _init) = indexing(
            r#""query":{"hits":[{"path":"Assets/GameBootstrapper.cs","startLine":1,"endLine":9,"content":"class GameBootstrapper {}","tokenCount":8,"fts":2,"rrf":0.02}]}"#,
        );
        let result = search(&registry, BOOT).await;
        assert!(content(&result).contains("1 hit(s)"));
        assert!(content(&result).contains(NOTE));
    })
    .unwrap();
}

/// Under a lease the context names the lease as the project and the real root besides.
fn leased(source: bool) -> Vec<String> {
    let (_dir, places) = places();
    let lease = format!("{}/lease", places.base);
    std::fs::create_dir(&lease).unwrap();
    let specs = vec![
        spec("unity:p", "unity-project", &places.root, r#""query":{}"#),
        spec("self:b", "self", "/elsewhere", r#""query":{}"#),
    ];
    run(async move {
        let log = Log::default();
        let registry = registry_of(&specs, &log);
        let (project, real) = if source {
            (lease.as_str(), Some(places.root.as_str()))
        } else {
            (places.root.as_str(), None)
        };
        let context = context_of(&registry, project, real);
        let result = execute("vault_search", &registry, FOO, context).await;
        assert!(!content(&result).contains("(hint:"));
        called(&log, "query")
    })
    .unwrap()
}

#[test]
fn resolves_the_project_vault_from_the_real_root_not_the_lease_path() {
    assert_eq!(leased(true), ["unity:p"]);
}

#[test]
fn behaves_the_same_without_a_lease() {
    assert_eq!(leased(false), ["unity:p"]);
}

#[test]
fn still_falls_back_and_says_so_when_no_vault_owns_the_project() {
    let specs = vec![spec("self:b", "self", "/elsewhere", r#""query":{}"#)];
    run(async move {
        let log = Log::default();
        let registry = registry_of(&specs, &log);
        let context = context_of(&registry, "/w6-lease", Some("/project"));
        let result = execute("vault_search", &registry, FOO, context).await;
        assert!(content(&result).contains("No vault indexed for projectPath"));
    })
    .unwrap();
}
