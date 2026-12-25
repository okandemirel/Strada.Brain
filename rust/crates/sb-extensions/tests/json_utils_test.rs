//! `skills/bundled/json-utils/json-utils.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod ext2;

use ext2::{call, on_runtime, plain_tool, strings_input};
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_js::json::{self, Object, Value};

async fn run(name: &str, input: Object) -> (String, bool) {
    call(&plain_tool(name), input, ToolContext::default()).await
}

async fn format(text: &str) -> (String, bool) {
    run("json_format", strings_input(&[("json", text)])).await
}

async fn query(text: &str, path: &str) -> (String, bool) {
    run(
        "json_query",
        strings_input(&[("json", text), ("path", path)]),
    )
    .await
}

async fn diff(a: &str, b: &str) -> (String, bool) {
    run("json_diff", strings_input(&[("a", a), ("b", b)])).await
}

fn has_error(result: &(String, bool), word: &str) -> bool {
    result.0.contains("Error") && result.0.contains(word) && result.1
}

fn lines_starting(content: &str, sign: &str) -> usize {
    content.split('\n').filter(|l| l.starts_with(sign)).count()
}

fn numbers(range: std::ops::Range<u32>) -> String {
    let items: Vec<String> = range.map(|i| i.to_string()).collect();
    std::format!("[{}]", items.join(","))
}

/// `levels` nested objects with `leaf` at the bottom.
fn nest(leaf: u32, levels: usize) -> String {
    std::format!("{}{leaf}{}", "{\"n\":".repeat(levels), "}".repeat(levels))
}

#[test]
fn pretty_prints_valid_json_by_default() {
    on_runtime(async {
        let (content, _) = format(r#"{"name":"strada","version":1}"#).await;
        assert_eq!(content, "{\n  \"name\": \"strada\",\n  \"version\": 1\n}");
    });
}

#[test]
fn minifies_json_when_minify_is_true() {
    on_runtime(async {
        let mut input = strings_input(&[("json", "{\n  \"a\": 1,\n  \"b\": 2\n}")]);
        input.insert("minify", Value::Bool(true));
        assert_eq!(run("json_format", input).await.0, r#"{"a":1,"b":2}"#);
    });
}

#[test]
fn format_returns_error_for_missing_json_parameter() {
    on_runtime(async {
        assert!(has_error(
            &run("json_format", Object::new()).await,
            "required"
        ));
    });
}

#[test]
fn format_returns_error_for_invalid_json() {
    on_runtime(async {
        assert!(has_error(&format("{broken").await, "Invalid JSON"));
    });
}

#[test]
fn handles_arrays() {
    on_runtime(async {
        assert_eq!(format("[1,2,3]").await.0, "[\n  1,\n  2,\n  3\n]");
    });
}

#[test]
fn handles_null_value() {
    on_runtime(async {
        assert_eq!(format("null").await.0, "null");
    });
}

#[test]
fn extracts_a_top_level_property() {
    on_runtime(async {
        assert_eq!(query(r#"{"name":"strada"}"#, "name").await.0, "strada");
    });
}

#[test]
fn extracts_a_nested_property() {
    on_runtime(async {
        let text = r#"{"data":{"user":{"name":"Okan"}}}"#;
        assert_eq!(query(text, "data.user.name").await.0, "Okan");
    });
}

#[test]
fn extracts_array_element_with_bracket_notation() {
    on_runtime(async {
        let text = r#"{"users":["Alice","Bob","Charlie"]}"#;
        assert_eq!(query(text, "users[1]").await.0, "Bob");
    });
}

#[test]
fn extracts_nested_array_element_property() {
    on_runtime(async {
        let text = r#"{"data":{"users":[{"name":"Alice"},{"name":"Bob"}]}}"#;
        assert_eq!(query(text, "data.users[0].name").await.0, "Alice");
    });
}

#[test]
fn returns_stringified_object_when_result_is_an_object() {
    on_runtime(async {
        let (content, _) = query(r#"{"data":{"nested":{"value":42}}}"#, "data.nested").await;
        assert_eq!(
            json::parse(&content).unwrap(),
            json::parse(r#"{"value":42}"#).unwrap()
        );
    });
}

#[test]
fn returns_stringified_array_when_result_is_an_array() {
    on_runtime(async {
        let (content, _) = query(r#"{"items":[1,2,3]}"#, "items").await;
        assert_eq!(
            json::parse(&content).unwrap(),
            json::parse("[1,2,3]").unwrap()
        );
    });
}

#[test]
fn query_returns_error_for_missing_json_parameter() {
    on_runtime(async {
        let input = strings_input(&[("path", "name")]);
        assert!(has_error(&run("json_query", input).await, "required"));
    });
}

#[test]
fn returns_error_for_missing_path_parameter() {
    on_runtime(async {
        let input = strings_input(&[("json", r#"{"a":1}"#)]);
        assert!(has_error(&run("json_query", input).await, "required"));
    });
}

#[test]
fn query_returns_error_for_invalid_json() {
    on_runtime(async {
        assert!(has_error(&query("not-json", "a").await, "Invalid JSON"));
    });
}

#[test]
fn returns_error_for_out_of_bounds_array_index() {
    on_runtime(async {
        assert!(has_error(
            &query(r#"{"items":[1,2]}"#, "items[5]").await,
            "out of bounds"
        ));
    });
}

#[test]
fn returns_error_for_accessing_property_on_non_object() {
    on_runtime(async {
        assert!(has_error(
            &query(r#"{"value":42}"#, "value.nested").await,
            "non-object"
        ));
    });
}

#[test]
fn handles_numeric_values() {
    on_runtime(async {
        assert_eq!(query(r#"{"count":42}"#, "count").await.0, "42");
    });
}

#[test]
fn handles_boolean_values() {
    on_runtime(async {
        assert_eq!(query(r#"{"active":true}"#, "active").await.0, "true");
    });
}

#[test]
fn handles_null_values_in_path() {
    on_runtime(async {
        assert!(has_error(
            &query(r#"{"data":null}"#, "data.child").await,
            "null/undefined"
        ));
    });
}

#[test]
fn reports_no_differences_for_identical_objects() {
    on_runtime(async {
        let text = r#"{"a":1,"b":2}"#;
        assert!(diff(text, text).await.0.contains("No differences found"));
    });
}

#[test]
fn detects_added_properties() {
    on_runtime(async {
        let (content, _) = diff(r#"{"name":"strada"}"#, r#"{"name":"strada","version":2}"#).await;
        assert!(content.contains("+ version") && content.contains("1 difference"));
    });
}

#[test]
fn detects_removed_properties() {
    on_runtime(async {
        let (content, _) = diff(r#"{"name":"strada","version":1}"#, r#"{"name":"strada"}"#).await;
        assert!(content.contains("- version") && content.contains("1 difference"));
    });
}

#[test]
fn detects_changed_values() {
    on_runtime(async {
        let a = r#"{"name":"strada","version":1}"#;
        let (content, _) = diff(a, r#"{"name":"strada","version":2}"#).await;
        assert!(content.contains("~ version") && content.contains("1 -> 2"));
        assert!(content.contains("1 difference"));
    });
}

#[test]
fn detects_nested_differences() {
    on_runtime(async {
        let a = r#"{"data":{"user":{"name":"Alice","age":30}}}"#;
        let b = r#"{"data":{"user":{"name":"Bob","age":30}}}"#;
        let (content, _) = diff(a, b).await;
        assert!(content.contains("~ data.user.name"));
        assert!(content.contains("\"Alice\"") && content.contains("\"Bob\""));
    });
}

#[test]
fn detects_array_differences() {
    on_runtime(async {
        let (content, _) = diff(r#"{"items":[1,2,3]}"#, r#"{"items":[1,2,4]}"#).await;
        assert!(content.contains("~ items[2]") && content.contains("3 -> 4"));
    });
}

#[test]
fn detects_added_array_elements() {
    on_runtime(async {
        let (content, _) = diff(r#"{"items":[1,2]}"#, r#"{"items":[1,2,3]}"#).await;
        assert!(content.contains("+ items[2]"));
    });
}

#[test]
fn detects_removed_array_elements() {
    on_runtime(async {
        let (content, _) = diff(r#"{"items":[1,2,3]}"#, r#"{"items":[1,2]}"#).await;
        assert!(content.contains("- items[2]"));
    });
}

#[test]
fn detects_multiple_differences() {
    on_runtime(async {
        let (content, _) = diff(r#"{"x":1,"y":2,"z":3}"#, r#"{"x":10,"y":2,"w":4}"#).await;
        for part in ["3 difference(s)", "~ x", "- z", "+ w"] {
            assert!(content.contains(part), "{content}");
        }
    });
}

#[test]
fn returns_error_for_missing_a_parameter() {
    on_runtime(async {
        let input = strings_input(&[("b", r#"{"x":1}"#)]);
        assert!(has_error(&run("json_diff", input).await, "required"));
    });
}

#[test]
fn returns_error_for_missing_b_parameter() {
    on_runtime(async {
        let input = strings_input(&[("a", r#"{"x":1}"#)]);
        assert!(has_error(&run("json_diff", input).await, "required"));
    });
}

#[test]
fn returns_error_for_invalid_json_in_a() {
    on_runtime(async {
        let result = diff("broken", r#"{"x":1}"#).await;
        assert!(result.0.contains("Error in a") && result.0.contains("Invalid JSON") && result.1);
    });
}

#[test]
fn returns_error_for_invalid_json_in_b() {
    on_runtime(async {
        let result = diff(r#"{"x":1}"#, "broken").await;
        assert!(result.0.contains("Error in b") && result.0.contains("Invalid JSON") && result.1);
    });
}

#[test]
fn handles_type_changes_between_object_and_array() {
    on_runtime(async {
        let (content, _) = diff(r#"{"data":{"x":1}}"#, r#"{"data":[1,2,3]}"#).await;
        assert!(content.contains("~ data") && content.contains("1 difference"));
    });
}

#[test]
fn compares_primitive_root_values() {
    on_runtime(async {
        let (content, _) = diff("42", "99").await;
        assert!(content.contains("~ (root)") && content.contains("42 -> 99"));
    });
}

#[test]
fn does_not_report_equality_for_documents_that_differ_below_the_depth_limit() {
    on_runtime(async {
        let (content, _) = diff(&nest(1, 55), &nest(2, 55)).await;
        assert!(!content.starts_with("No differences found"));
        assert!(content.contains("not compared") && content.contains("deeper than 50"));
    });
}

#[test]
fn still_finds_a_difference_within_the_depth_limit_with_no_note() {
    on_runtime(async {
        let (content, _) = diff(&nest(1, 50), &nest(2, 50)).await;
        assert!(content.contains("Found 1 difference(s)") && !content.contains("not compared"));
    });
}

#[test]
fn says_the_list_is_incomplete_when_it_stops_at_1000_differences() {
    on_runtime(async {
        let (content, _) = diff(&numbers(0..1500), &numbers(1..1501)).await;
        assert!(content.contains("Found at least 1000 difference(s)"));
        assert!(content.contains("stopped at 1000"));
        assert_eq!(lines_starting(&content, "~ "), 1000);
    });
}

#[test]
fn applies_the_1000_cap_to_added_array_elements_and_keys_too() {
    on_runtime(async {
        let (content, _) = diff("[]", &numbers(0..1500)).await;
        assert_eq!(lines_starting(&content, "+ "), 1000);
        assert!(content.contains("stopped at 1000"));

        let members: Vec<String> = (0..1500).map(|i| std::format!("\"k{i}\":{i}")).collect();
        let (content, _) = diff(&std::format!("{{{}}}", members.join(",")), "{}").await;
        assert_eq!(lines_starting(&content, "- "), 1000);
        assert!(content.contains("stopped at 1000"));
    });
}

#[test]
fn keeps_the_plain_count_when_exactly_every_difference_was_listed() {
    on_runtime(async {
        let (content, _) = diff(&numbers(0..1000), &numbers(1..1001)).await;
        assert!(content.contains("Found 1000 difference(s)") && !content.contains("stopped at"));
    });
}
