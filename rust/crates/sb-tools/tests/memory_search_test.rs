//! `src/agents/tools/memory-search.test.ts`

#![allow(clippy::unwrap_used)]

mod common;
mod misc_support;

use common::{Log, array, get, get_num, get_str, object, text, tool_for};
use misc_support::{Reply, call, context, project};
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_js::json::Value;

/// One call over the recorded manager: what it answered and what it was asked to retrieve.
fn search(
    memory: Value,
    input: Vec<(&'static str, Value)>,
    who: Option<(&str, &str)>,
) -> (Reply, Value) {
    let (_dir, root) = project();
    let context = ToolContext {
        chat_id: who.map(|(chat, _)| chat.to_owned()),
        user_id: who.map(|(_, user)| user.to_owned()),
        ..context(&root)
    };
    sb_rt::run(async move {
        let log = Log::default();
        let tool = tool_for("memory_search", &object(vec![("memory", memory)]), &log);
        let reply = call(tool.as_ref(), input, context).await;
        let asked = log.borrow().first().map_or(Value::Undefined, |c| match c {
            Value::Array(parts) => parts.get(1).cloned().unwrap_or(Value::Undefined),
            _ => Value::Undefined,
        });
        (reply, asked)
    })
    .unwrap()
}

fn nothing() -> Value {
    object(vec![("results", array(vec![]))])
}

fn query(said: &str) -> Vec<(&'static str, Value)> {
    vec![("query", text(said))]
}

#[test]
fn returns_error_when_query_is_empty() {
    let (result, _) = search(nothing(), query(""), None);
    assert!(result.failed());
    assert!(result.content.contains("'query' is required"));
}

#[test]
fn returns_no_results_message_when_nothing_found() {
    let stats = object(vec![
        ("totalEntries", Value::Number(5.0)),
        ("conversationCount", Value::Number(3.0)),
        ("noteCount", Value::Number(2.0)),
    ]);
    let memory = object(vec![("results", array(vec![])), ("stats", stats)]);
    let (result, _) = search(memory, query("combat system"), None);
    assert_eq!(result.is_error, None);
    assert!(result.content.contains("No relevant memories found"));
    assert!(result.content.contains("5 total entries"));
}

#[test]
fn returns_formatted_results_when_memories_found() {
    let entry = object(vec![
        ("id", text("mem_test-id")),
        ("type", text("conversation")),
        ("chatId", text("chat1")),
        ("content", text("Created DamageSystem for combat module")),
        ("createdAt", Value::Number(sb_rt::date_now())),
        ("tags", array(vec![text("combat")])),
    ]);
    let found = object(vec![("entry", entry), ("score", Value::Number(0.85))]);
    let memory = object(vec![("results", array(vec![found]))]);
    let (result, _) = search(memory, query("damage system"), None);
    assert!(result.content.contains("Found 1 relevant memory"));
    assert!(result.content.contains("CONVERSATION"));
    assert!(result.content.contains("85.0% match"));
    assert!(result.content.contains("DamageSystem"));
    assert!(result.content.contains("chat1"));
    assert!(result.content.contains("combat"));
}

#[test]
fn passes_type_filter_to_memory_manager() {
    let mut input = query("test");
    input.push(("type", text("note")));
    let (_, asked) = search(nothing(), input, None);
    assert_eq!(get_str(&asked, "mode").as_deref(), Some("text"));
    assert_eq!(get_str(&asked, "query").as_deref(), Some("test"));
    assert_eq!(get(&asked, "types"), Some(&array(vec![text("note")])));
}

#[test]
fn scopes_the_search_to_the_callers_chat_and_user() {
    let (_, asked) = search(nothing(), query("test"), Some(("bob-dm", "bob")));
    let scope = object(vec![("chatId", text("bob-dm")), ("userId", text("bob"))]);
    assert_eq!(get(&asked, "scope"), Some(&scope));
}

#[test]
fn narrows_a_caller_with_no_chat_to_entries_no_chat_owns_never_everyones() {
    let (_, asked) = search(nothing(), query("test"), None);
    let scope = object(vec![("chatId", text("default"))]);
    assert_eq!(get(&asked, "scope"), Some(&scope));
}

#[test]
fn clamps_limit_to_max_10() {
    let mut input = query("test");
    input.push(("limit", Value::Number(50.0)));
    let (_, asked) = search(nothing(), input, None);
    assert_eq!(get_str(&asked, "query").as_deref(), Some("test"));
    assert_eq!(get_num(&asked, "limit"), Some(10.0));
}

#[test]
fn clamps_limit_to_min_1() {
    let mut input = query("test");
    input.push(("limit", Value::Number(0.0)));
    let (_, asked) = search(nothing(), input, None);
    assert_eq!(get_str(&asked, "query").as_deref(), Some("test"));
    assert_eq!(get_num(&asked, "limit"), Some(1.0));
}

#[test]
fn handles_memory_search_failure_gracefully() {
    let memory = object(vec![("fail", text("DB error"))]);
    let (result, _) = search(memory, query("test"), None);
    assert!(result.failed());
    assert!(result.content.contains("memory search failed"));
}
