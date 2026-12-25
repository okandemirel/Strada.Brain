//! `src/agents/tools/code-search.test.ts`

#![allow(clippy::unwrap_used)]

mod common;
mod misc_support;

use std::rc::Rc;

use common::{Log, array, object, text, tool_for};
use misc_support::{
    Reply, StandInRag, call, chunk, context, matches, project, vector_entry, write,
};
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_js::json::Value;
use sb_tools::agents::tools::code_search::CodeSearchTool;
use sb_tools::agents::tools::search::GrepSearchTool;

fn number(value: f64) -> Value {
    Value::Number(value)
}

/// One call over the recorded pipeline: what it answered and what was asked of it.
fn run(rag: Vec<(&'static str, Value)>, input: Vec<(&'static str, Value)>) -> (Reply, Vec<Value>) {
    let (_dir, root) = project();
    let context = context(&root);
    recorded(object(rag), input, context)
}

fn recorded(
    rag: Value,
    input: Vec<(&'static str, Value)>,
    context: ToolContext,
) -> (Reply, Vec<Value>) {
    sb_rt::run(async move {
        let log = Log::default();
        let tool = tool_for("code_search", &object(vec![("rag", rag)]), &log);
        let reply = call(tool.as_ref(), input, context).await;
        let calls = log.borrow().clone();
        (reply, calls)
    })
    .unwrap()
}

/// The query and the options of the only search.
fn searched(calls: &[Value]) -> (Value, Value) {
    let [Value::Array(call)] = calls else {
        panic!("one search, got {calls:?}");
    };
    assert_eq!(call[0], text("search"));
    (call[1].clone(), call[2].clone())
}

fn result_of_damage_system() -> Value {
    let chunk = object(vec![
        ("id", text("chunk-1")),
        ("filePath", text("Assets/Combat/DamageSystem.cs")),
        (
            "content",
            text(
                "public float CalculateDamage(float base, float multiplier) {\n  return base * multiplier;\n}",
            ),
        ),
        ("startLine", number(42.0)),
        ("endLine", number(44.0)),
        ("kind", text("method")),
        ("symbol", text("CalculateDamage")),
        ("parentSymbol", text("DamageSystem")),
        ("namespace", text("Game.Combat")),
        ("contentHash", text("abc123")),
        ("indexedAt", number(0.0)),
    ]);
    object(vec![
        ("chunk", chunk),
        ("vectorScore", number(0.9)),
        ("finalScore", number(0.88)),
    ])
}

fn query(said: &str) -> Vec<(&'static str, Value)> {
    vec![("query", text(said))]
}

#[test]
fn returns_formatted_results_with_code_blocks() {
    let rag = vec![("results", array(vec![result_of_damage_system()]))];
    let (result, _) = run(rag, query("damage calculation"));
    assert_eq!(result.is_error, None);
    for part in [
        "Found 1 result(s)",
        "Assets/Combat/DamageSystem.cs",
        "L42–44",
        "CalculateDamage",
        "Game.Combat",
        "88.0% match",
        "```",
        "CalculateDamage(float base, float multiplier)",
    ] {
        assert!(result.content.contains(part), "{part}: {}", result.content);
    }
}

#[test]
fn returns_no_results_message_when_empty() {
    let (result, _) = run(vec![], query("nonexistent concept"));
    assert_eq!(result.is_error, None);
    assert!(result.content.contains("No results found"));
    assert!(result.content.contains("nonexistent concept"));
}

#[test]
fn returns_error_when_query_is_empty() {
    let (result, _) = run(vec![], query(""));
    assert!(result.failed());
    assert!(result.content.contains("'query' is required"));
}

#[test]
fn respects_limit_parameter_clamped_to_1_15() {
    for (limit, top_k) in [(0.0, 1.0), (100.0, 15.0)] {
        let mut input = query("test");
        input.push(("limit", number(limit)));
        let (_, calls) = run(vec![], input);
        let (asked, options) = searched(&calls);
        assert_eq!(asked, text("test"));
        assert_eq!(common::get_num(&options, "topK"), Some(top_k));
    }
}

#[test]
fn passes_kind_filter_to_search() {
    let mut input = query("health");
    input.push(("kind", text("method")));
    let (_, calls) = run(vec![], input);
    let (asked, options) = searched(&calls);
    assert_eq!(asked, text("health"));
    assert_eq!(
        common::get(&options, "kinds"),
        Some(&array(vec![text("method")]))
    );
}

#[test]
fn handles_search_error_gracefully() {
    let rag = vec![("fail", text("embedding service unavailable"))];
    let (result, _) = run(rag, query("player logic"));
    assert!(result.failed());
    assert!(result.content.contains("code search failed"));
}

// ── file_pattern ──────────────────────────────────────────────────────────────

/// One scoped search of a project at `/game` over `hits` (id, file, score against the query).
fn search_scoped(
    hits: &'static [(&'static str, &'static str, f64)],
    query: &'static str,
    pattern: &'static str,
) -> Reply {
    let (_dir, root) = project();
    let store = format!("{root}/store");
    let context = context("/game");
    sb_rt::run(async move {
        let rag = StandInRag::new(&store, 4, |_| vec![1.0, 0.0, 0.0, 0.0]);
        let entries = hits
            .iter()
            .map(|&(id, file, score)| {
                let vector = vec![score, (1.0 - score * score).sqrt(), 0.0, 0.0];
                vector_entry(vector, chunk(id, file, &format!("damage {id}"), "method"))
            })
            .collect();
        rag.store.upsert(entries).await.unwrap();
        let tool = CodeSearchTool::new(Rc::new(rag));
        let input = vec![("query", text(query)), ("file_pattern", text(pattern))];
        call(&tool, input, context).await
    })
    .unwrap()
}

#[test]
fn restricts_a_real_search_to_the_files_the_glob_names_relative_to_the_project() {
    let result = search_scoped(
        &[
            ("hud", "/game/Assets/Scripts/UI/Hud.cs", 0.9),
            ("damage", "/game/Assets/Scripts/Combat/Damage.cs", 0.8),
        ],
        "damage calculation",
        "**/Combat/**",
    );
    assert!(result.content.contains("Found 1 result(s)"));
    assert!(
        result
            .content
            .contains("/game/Assets/Scripts/Combat/Damage.cs")
    );
    assert!(!result.content.contains("Hud.cs"));
    assert!(result.content.contains("'**/Combat/**'"));
}

#[test]
fn passes_the_project_root_the_glob_is_relative_to() {
    let input = vec![
        ("query", text("damage")),
        ("file_pattern", text("Assets/**")),
    ];
    let (_, calls) = recorded(object(vec![]), input, context("/game"));
    let (asked, options) = searched(&calls);
    assert_eq!(asked, text("damage"));
    assert_eq!(
        common::get(&options, "filePattern"),
        Some(&text("Assets/**"))
    );
    assert_eq!(
        common::get(&options, "filePatternRoot"),
        Some(&text("/game"))
    );
}

#[test]
fn a_miss_names_the_pattern_and_says_files_outside_it_were_not_searched() {
    let result = search_scoped(
        &[("hud", "/game/Assets/Scripts/UI/Hud.cs", 0.9)],
        "damage calculation",
        "**/Combat/**",
    );
    assert!(
        matches(
            &result.content,
            r#"^No results found for: "damage calculation" in files matching '\*\*/Combat/\*\*'"#
        ),
        "{}",
        result.content
    );
    assert!(matches(
        &result.content,
        "outside that pattern were NOT searched"
    ));
}

#[test]
fn finds_the_in_scope_chunk_through_the_file_vector_store_fallback_past_100_chunks() {
    let (_dir, root) = project();
    let store = format!("{root}/store");
    let context = context("/game");
    let result = sb_rt::run(async move {
        let dims = 8;
        let mut seed: u64 = 11;
        let mut next = move || {
            seed = (seed * 1_103_515_245 + 12_345) % 2_147_483_648;
            (seed as f64 / 2_147_483_648.0) * 2.0 - 1.0
        };
        let query: Vec<f64> = (0..dims).map(|_| next()).collect();
        let embedded = query.clone();
        let rag = StandInRag::new(&store, dims, move |_| embedded.clone());
        let mut entries: Vec<_> = (0..399)
            .map(|i| {
                let id = format!("ui-{i}");
                let file = format!("/game/Assets/Scripts/UI/Panel{i}.cs");
                let vector = (0..dims).map(|_| next()).collect();
                vector_entry(vector, chunk(&id, &file, &format!("damage {id}"), "method"))
            })
            .collect();
        entries.push(vector_entry(
            query,
            chunk(
                "damage",
                "/game/Assets/Scripts/Combat/Damage.cs",
                "damage damage",
                "method",
            ),
        ));
        rag.store.upsert(entries).await.unwrap();
        let input = vec![
            ("query", text("damage calculation")),
            ("file_pattern", text("**/Combat/**")),
        ];
        call(&CodeSearchTool::new(Rc::new(rag)), input, context).await
    })
    .unwrap();
    assert!(result.content.contains("Found 1 result(s)"));
    assert!(
        result
            .content
            .contains("/game/Assets/Scripts/Combat/Damage.cs")
    );
}

#[test]
fn matches_a_file_pattern_with_grep_searchs_case_rule_on_this_platform() {
    let (_dir, dir) = project();
    write(
        &dir,
        "Assets/Combat/Damage.cs",
        "class Damage { int damage; }\n",
    );
    let file = format!("{dir}/Assets/Combat/Damage.cs");
    let store = format!("{dir}/store");
    let (first, second) = (context(&dir), context(&dir));
    let (grep, code) = sb_rt::run(async move {
        let grep = call(
            &GrepSearchTool::default(),
            vec![
                ("pattern", text("damage")),
                ("file_pattern", text("**/combat/**")),
            ],
            first,
        )
        .await;
        let rag = StandInRag::new(&store, 4, |_| vec![1.0, 0.0, 0.0, 0.0]);
        let made = chunk("damage", &file, "damage damage", "method");
        rag.store
            .upsert(vec![vector_entry(vec![0.9, 0.1, 0.0, 0.0], made)])
            .await
            .unwrap();
        let input = vec![
            ("query", text("damage")),
            ("file_pattern", text("**/combat/**")),
        ];
        let code = call(&CodeSearchTool::new(Rc::new(rag)), input, second).await;
        (grep, code)
    })
    .unwrap();

    let grep_found = grep.content.contains("Damage.cs:1:");
    let code_found = code.content.contains("Found 1 result(s)");
    assert_eq!(code_found, grep_found);
    assert_eq!(grep_found, cfg!(any(target_os = "macos", windows)));
}

#[test]
fn refuses_the_file_pattern_grep_search_refuses_and_one_too_costly_to_match_saying_why() {
    for pattern in ["../Secrets/**", "/Users/me/game/Assets/**"] {
        let input = vec![("query", text("damage")), ("file_pattern", text(pattern))];
        let (result, calls) = recorded(object(vec![]), input, context("/game"));
        assert!(result.failed(), "{pattern}");
        assert!(
            result
                .content
                .contains("must not contain '..' or absolute paths")
        );
        assert!(calls.is_empty());
    }
    let input = vec![
        ("query", text("damage")),
        ("file_pattern", text("{a,b}".repeat(12))),
    ];
    let (bomb, calls) = recorded(object(vec![]), input, context("/game"));
    assert!(bomb.failed());
    assert!(matches(&bomb.content, "alternatives"));
    assert!(calls.is_empty());
}
