//! `tests/vault/vault-search-tool.test.ts`, `vault-search-tool.scoping.test.ts` and
//! `vault-tools.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod w6t2_vault_support;

use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
use sb_js::json::Value;
use sb_rt::run;
use w6t2_vault_support::*;

/// One search on vaults of the case, the context's project at `project`, and who was queried.
fn searched(
    specs: Vec<Value>,
    project: &'static str,
    input: &'static str,
) -> (ToolExecutionResult, Vec<Value>) {
    run(async move {
        let log = Log::default();
        let registry = registry_of(&specs, &log);
        let context = context_of(&registry, project, None);
        let result = execute("vault_search", &registry, input, context).await;
        let log = log.borrow().clone();
        (result, log)
    })
    .unwrap()
}

/// `[path, startLine, endLine, content, fts, hnsw, rrf]` of each hit.
fn holding(id: &str, kind: &str, root: &str, hits: &[&str]) -> Value {
    let hits: Vec<String> = hits
        .iter()
        .map(|hit| {
            let all = json(hit);
            let Value::Array(all) = &all else {
                panic!("not a hit: {hit}")
            };
            let members = [
                "path",
                "startLine",
                "endLine",
                "content",
                "fts",
                "hnsw",
                "rrf",
            ];
            let mut hit: Vec<(&str, Value)> =
                members.into_iter().zip(all.iter().cloned()).collect();
            hit.push(("tokenCount", Value::Number(3.0)));
            sb_js::json::stringify(&object(hit)).unwrap()
        })
        .collect();
    let query = format!(r#""query":{{"hits":[{}]}}"#, hits.join(","));
    spec(id, kind, root, &query)
}

fn queried(log: &[Value]) -> Vec<String> {
    log.iter()
        .filter_map(|call| match call {
            Value::Array(call) if call[0] == text("query") => match &call[1] {
                Value::String(id) => Some(id.to_string_lossy()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn v1(hits: &[&str]) -> Vec<Value> {
    vec![holding("v1", "unity-project", "/tmp/v1", hits)]
}

const PROJECT: &str = "/tmp/project";

// vault-search-tool.test.ts

#[test]
fn rejects_empty_query() {
    let (result, _) = searched(v1(&[]), PROJECT, r#"{"query":""}"#);
    assert!(is_error(&result));
    let said = content(&result).to_lowercase();
    let after = said.split("at least ").nth(1).unwrap();
    assert!(after.contains(" characters"));
}

#[test]
fn rejects_query_shorter_than_minimum_length() {
    let (result, _) = searched(v1(&[]), PROJECT, r#"{"query":"a"}"#);
    assert!(is_error(&result));
}

#[test]
fn accepts_valid_query_of_exactly_minimum_length() {
    let (result, _) = searched(v1(&[]), PROJECT, r#"{"query":"ok"}"#);
    assert_eq!(result.is_error, None);
}

#[test]
fn coerces_unknown_mode_values_to_hybrid() {
    let (result, _) = searched(
        v1(&[r#"["src/a.ts",1,3,"hybrid-chunk",0.5,0.8,0.9]"#]),
        PROJECT,
        r#"{"query":"hello","mode":"not-a-real-mode"}"#,
    );
    assert_eq!(result.is_error, None);
    assert!(content(&result).contains("hybrid-chunk"));
}

#[test]
fn passes_documented_search_filters_through_to_the_vault_query() {
    let (_, log) = searched(
        v1(&[]),
        PROJECT,
        r#"{"query":"hello","budgetTokens":1200,"langFilter":["typescript","markdown"],"pathGlob":"src/**/*.ts","focusFiles":["src/a.ts"]}"#,
    );
    let asked = json(
        r#"["query","v1",{"text":"hello","topK":8,"budgetTokens":1200,"langFilter":["typescript","markdown"],"pathGlob":"src/**/*.ts","focusFiles":["src/a.ts"]}]"#,
    );
    assert!(log.contains(&asked), "{log:?}");
}

#[test]
fn returns_top_k_hits_with_the_citation_format_and_items_affected_metadata() {
    let (result, _) = searched(
        v1(&[
            r#"["src/a.ts",10,20,"alpha-body",0.9,0.8,0.95]"#,
            r#"["src/b.ts",1,5,"beta-body",0.7,0.6,0.85]"#,
            r#"["src/c.ts",30,40,"gamma-body",0.5,0.4,0.75]"#,
            r#"["src/d.ts",50,60,"delta-body",0.3,0.2,0.5]"#,
        ]),
        PROJECT,
        r#"{"query":"pattern","topK":3}"#,
    );
    assert_eq!(result.is_error, None);
    let shown = content(&result);
    for wanted in ["src/a.ts:10-20", "src/b.ts:1-5", "src/c.ts:30-40"] {
        assert!(shown.contains(wanted), "{wanted}: {shown}");
    }
    assert!(!shown.contains("src/d.ts:50-60"));
    let answer = result_value(result);
    let metadata = get(&answer, "metadata").unwrap();
    assert_eq!(get(metadata, "itemsAffected"), Some(&Value::Number(3.0)));
    for number in ["executionTimeMs", "tokensUsed"] {
        assert!(matches!(get(metadata, number), Some(Value::Number(_))));
    }
    assert!(get_bool(metadata, "truncated"));
}

const FTS: &str = "fts-only-content";
const SEMANTIC: &str = "semantic-only-content";
const BOTH: &str = "both-content";

/// What a search in `mode` shows of a hit of each channel and one of both.
fn shown_in(input: &'static str, shown: &[&str], hidden: &[&str]) -> ToolExecutionResult {
    let (result, _) = searched(
        v1(&[
            r#"["fts.ts",1,2,"fts-only-content",0.9,null,0.5]"#,
            r#"["sem.ts",1,2,"semantic-only-content",null,0.9,0.5]"#,
            r#"["both.ts",1,2,"both-content",0.8,0.85,0.95]"#,
        ]),
        PROJECT,
        input,
    );
    for wanted in shown {
        assert!(content(&result).contains(wanted), "{wanted}");
    }
    for dropped in hidden {
        assert!(!content(&result).contains(dropped), "{dropped}");
    }
    result
}

#[test]
fn fts_mode_drops_hits_with_no_fts_score() {
    shown_in(r#"{"query":"xx","mode":"fts"}"#, &[FTS, BOTH], &[SEMANTIC]);
}

#[test]
fn semantic_mode_drops_hits_with_no_hnsw_score() {
    shown_in(
        r#"{"query":"xx","mode":"semantic"}"#,
        &[SEMANTIC, BOTH],
        &[FTS],
    );
}

#[test]
fn hybrid_mode_fuses_everything_via_rrf() {
    let result = shown_in(
        r#"{"query":"xx","mode":"hybrid"}"#,
        &[FTS, SEMANTIC, BOTH],
        &[],
    );
    assert_eq!(result.metadata.unwrap().items_affected, Some(3.0));
}

#[test]
fn returns_a_graceful_result_when_there_is_no_vault_registry_on_the_context() {
    let result = run(async {
        let registry = registry_of(&[], &Log::default());
        let mut context = context_of(&registry, "/tmp", None);
        context.vault_registry = None;
        execute("vault_search", &registry, r#"{"query":"hello"}"#, context).await
    })
    .unwrap();
    assert!(!is_error(&result));
    let said = content(&result).to_lowercase();
    assert!(said.contains("vault unavailable") || said.contains("no vault registry"));
}

#[test]
fn reports_no_vaults_registered_when_registry_is_empty() {
    let (result, _) = searched(Vec::new(), PROJECT, r#"{"query":"hello"}"#);
    let said = content(&result).to_lowercase();
    assert!(said.contains("no vaults registered"));
}

#[test]
fn reports_vault_not_found_when_vault_id_targets_a_missing_vault() {
    let input = r#"{"query":"hello","vaultId":"does-not-exist"}"#;
    let (result, _) = searched(v1(&[]), PROJECT, input);
    assert!(is_error(&result));
    let said = content(&result).to_lowercase();
    assert!(said.contains("vault not found"));
}

fn two_vaults() -> Vec<Value> {
    vec![
        holding(
            "vaultA",
            "unity-project",
            "/tmp/vaultA",
            &[r#"["a.ts",1,2,"from-A",0.9,0.9,0.95]"#],
        ),
        holding(
            "vaultB",
            "unity-project",
            "/tmp/vaultB",
            &[r#"["b.ts",1,2,"from-B",0.9,0.9,0.95]"#],
        ),
    ]
}

#[test]
fn queries_only_the_targeted_vault_when_vault_id_is_provided() {
    let input = r#"{"query":"pattern","vaultId":"vaultA"}"#;
    let (result, log) = searched(two_vaults(), PROJECT, input);
    assert_eq!(result.is_error, None);
    assert_eq!(queried(&log), ["vaultA"]);
    assert!(content(&result).contains("from-A"));
    assert!(!content(&result).contains("from-B"));
}

#[test]
fn queries_all_registered_vaults_when_vault_id_is_omitted() {
    let (result, log) = searched(two_vaults(), PROJECT, r#"{"query":"pattern"}"#);
    assert_eq!(result.is_error, None);
    assert_eq!(queried(&log), ["vaultA", "vaultB"]);
    assert!(content(&result).contains("from-A"));
    assert!(content(&result).contains("from-B"));
}

// vault-search-tool.scoping.test.ts

const ANYTHING: &str = r#"{"query":"anything"}"#;

fn project_and_self() -> Vec<Value> {
    vec![
        holding(
            "project",
            "unity-project",
            "/tmp/scoping-project",
            &[r#"["src/proj.ts",1,3,"from-project-vault",0.9,0.9,0.95]"#],
        ),
        holding(
            "self",
            "self",
            "/tmp/scoping-self",
            &[r#"["src/self.ts",1,3,"from-self-vault",0.9,0.9,0.95]"#],
        ),
    ]
}

#[test]
fn a_no_vault_id_and_a_project_vault_queries_only_the_project_vault() {
    let (result, log) = searched(project_and_self(), "/tmp/scoping-project", ANYTHING);
    assert_eq!(result.is_error, None);
    assert_eq!(queried(&log), ["project"]);
    assert!(content(&result).contains("from-project-vault"));
    assert!(!content(&result).contains("from-self-vault"));
}

#[test]
fn b_explicit_vault_id_self_queries_only_the_self_vault() {
    let input = r#"{"query":"anything","vaultId":"self"}"#;
    let (result, log) = searched(project_and_self(), "/tmp/scoping-project", input);
    assert_eq!(result.is_error, None);
    assert_eq!(queried(&log), ["self"]);
    assert!(content(&result).contains("from-self-vault"));
    assert!(!content(&result).contains("from-project-vault"));
}

#[test]
fn c_a_project_without_an_indexed_vault_falls_back_to_all_vaults_and_emits_a_hint() {
    let (result, log) = searched(project_and_self(), "/tmp/unindexed-project", ANYTHING);
    assert_eq!(result.is_error, None);
    assert_eq!(queried(&log), ["project", "self"]);
    let shown = content(&result);
    let hint = shown.split("hint:").nth(1).unwrap();
    let hint = hint.lines().next().unwrap();
    assert!(hint.contains("No vault indexed for projectPath"));
}

#[test]
fn d_no_project_path_on_context_falls_back_to_all_vaults() {
    let (result, log) = searched(project_and_self(), "", ANYTHING);
    assert_eq!(result.is_error, None);
    assert_eq!(queried(&log), ["project", "self"]);
}

// vault-tools.test.ts

/// One call of `tool` on the vault "unity:abc".
fn on_abc(tool: &'static str) -> String {
    let abc = spec(
        "unity:abc",
        "unity-project",
        PROJECT,
        r#""sync":{"changed":3,"durationMs":120},"stats":{"fileCount":10,"chunkCount":50,"dbBytes":2048}"#,
    );
    run(async move {
        let registry = registry_of(&[abc], &Log::default());
        let context = context_of(&registry, PROJECT, None);
        let input = r#"{"vaultId":"unity:abc"}"#;
        content(&execute(tool, &registry, input, context).await)
    })
    .unwrap()
}

#[test]
fn vault_init_tool_reports_initialization() {
    assert!(on_abc("vault_init").contains("initialized"));
}

#[test]
fn vault_init_tool_registers_and_initializes_a_vault_from_root_path() {
    let outcome = w6t2_vault_support::run(json(
        r#"{"tool":"vault_init","input":{"rootPath":"$T"},"ticks":false,"factory":{"allowed":["$T"],"vault":{"id":"unity:new","kind":"unity-project","root":"$T","init":{},"startWatch":{}}}}"#,
    ));
    assert_eq!(
        items(&outcome, "log"),
        items(
            &json(
                r#"{"log":[["createVault","$T"],["init","unity:new"],["startWatch","unity:new"]]}"#
            ),
            "log"
        )
    );
    // Tracked: the registry knows how the init went.
    assert_eq!(
        items(&outcome, "states"),
        [json(r#"["unity:new","ready"]"#)]
    );
    let said = get_str(get(&outcome, "result").unwrap(), "content").unwrap();
    assert!(said.contains("unity:new initialized"));
}

#[test]
fn vault_sync_tool_shows_changed_count() {
    let said = on_abc("vault_sync");
    let after = said.split("3 ").nth(1).unwrap();
    assert!(after.contains("file"));
    assert!(said.contains("120"));
}

#[test]
fn vault_status_tool_shows_stats() {
    let said = on_abc("vault_status");
    assert!(said.contains("10 files"));
    assert!(said.contains("50 chunks"));
}
