//! `src/skills/frontmatter-parser.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use sb_extensions::skills::frontmatter_parser::{ParsedFrontmatter, parse_frontmatter};
use sb_js::json::{Object, Value};

/// `data.<key>` as a string.
fn text<'a>(parsed: &'a ParsedFrontmatter, key: &str) -> Option<&'a Value> {
    parsed.data.get(key)
}

fn string(s: &str) -> Value {
    Value::from(s)
}

fn strings(items: &[&str]) -> Value {
    Value::Array(items.iter().map(|s| Value::from(*s)).collect())
}

fn member(parsed: &ParsedFrontmatter, object: &str, key: &str) -> Option<Value> {
    parsed
        .data
        .get(object)
        .and_then(Value::as_object)
        .unwrap()
        .get(key)
        .cloned()
}

#[test]
fn parses_basic_key_value_pairs() {
    let parsed = parse_frontmatter(
        "---\nname: gmail\nversion: 1.0.0\ndescription: Gmail integration\n---\n",
    );
    assert_eq!(text(&parsed, "name"), Some(&string("gmail")));
    assert_eq!(text(&parsed, "version"), Some(&string("1.0.0")));
    assert_eq!(
        text(&parsed, "description"),
        Some(&string("Gmail integration"))
    );
    assert_eq!(parsed.content, "");
}

#[test]
fn parses_json_style_arrays() {
    let parsed = parse_frontmatter("---\ncapabilities: [\"email.read\", \"email.send\"]\n---\n");
    assert_eq!(
        text(&parsed, "capabilities"),
        Some(&strings(&["email.read", "email.send"]))
    );
}

#[test]
fn parses_empty_arrays() {
    let parsed = parse_frontmatter("---\ntags: []\n---\n");
    assert_eq!(text(&parsed, "tags"), Some(&strings(&[])));
}

#[test]
fn parses_nested_objects_via_2_space_indentation() {
    let parsed = parse_frontmatter(
        "---\nrequires:\n  bins: [\"node\"]\n  env: [\"API_KEY\", \"API_SECRET\"]\n  config: [\"llm.provider\"]\n---\n",
    );
    assert_eq!(
        member(&parsed, "requires", "bins"),
        Some(strings(&["node"]))
    );
    assert_eq!(
        member(&parsed, "requires", "env"),
        Some(strings(&["API_KEY", "API_SECRET"]))
    );
    assert_eq!(
        member(&parsed, "requires", "config"),
        Some(strings(&["llm.provider"]))
    );
}

#[test]
fn parses_multiple_nested_objects() {
    let parsed =
        parse_frontmatter("---\nrequires:\n  bins: [\"node\"]\nsettings:\n  timeout: 30\n---\n");
    assert_eq!(
        member(&parsed, "requires", "bins"),
        Some(strings(&["node"]))
    );
    assert_eq!(
        member(&parsed, "settings", "timeout"),
        Some(Value::Number(30.0))
    );
}

#[test]
fn handles_double_quoted_strings_containing_colons() {
    let parsed = parse_frontmatter("---\ndescription: \"foo: bar\"\n---\n");
    assert_eq!(text(&parsed, "description"), Some(&string("foo: bar")));
}

#[test]
fn handles_double_quoted_strings_with_complex_content() {
    let parsed = parse_frontmatter(
        "---\ndescription: \"Supports: read, write, and delete operations\"\n---\n",
    );
    assert_eq!(
        text(&parsed, "description"),
        Some(&string("Supports: read, write, and delete operations"))
    );
}

#[test]
fn returns_empty_data_when_no_frontmatter_markers_exist() {
    let raw = "# Hello World\nThis is just content.";
    let parsed = parse_frontmatter(raw);
    assert_eq!(parsed.data, Object::new());
    assert_eq!(parsed.content, raw);
}

#[test]
fn returns_empty_data_when_first_line_is_not_a_fence() {
    let raw = "name: test\n---\nsomething\n---";
    let parsed = parse_frontmatter(raw);
    assert_eq!(parsed.data, Object::new());
    assert_eq!(parsed.content, raw);
}

#[test]
fn returns_empty_data_for_empty_frontmatter_block() {
    let parsed = parse_frontmatter("---\n---\nContent here.");
    assert_eq!(parsed.data, Object::new());
    assert_eq!(parsed.content, "Content here.");
}

#[test]
fn preserves_content_after_frontmatter() {
    let parsed =
        parse_frontmatter("---\nname: test\n---\n# Title\n\nParagraph one.\n\nParagraph two.");
    assert_eq!(text(&parsed, "name"), Some(&string("test")));
    assert_eq!(
        parsed.content,
        "# Title\n\nParagraph one.\n\nParagraph two."
    );
}

#[test]
fn preserves_multiline_content_with_blank_lines() {
    let parsed =
        parse_frontmatter("---\nname: test\n---\n\nFirst line after blank.\n\nAnother section.");
    assert_eq!(text(&parsed, "name"), Some(&string("test")));
    assert_eq!(
        parsed.content,
        "\nFirst line after blank.\n\nAnother section."
    );
}

#[test]
fn parses_boolean_values() {
    let parsed = parse_frontmatter("---\nenabled: true\ndisabled: false\n---\n");
    assert_eq!(text(&parsed, "enabled"), Some(&Value::Bool(true)));
    assert_eq!(text(&parsed, "disabled"), Some(&Value::Bool(false)));
}

#[test]
fn parses_numeric_values() {
    let parsed = parse_frontmatter("---\ntimeout: 30\nrate: 1.5\n---\n");
    assert_eq!(text(&parsed, "timeout"), Some(&Value::Number(30.0)));
    assert_eq!(text(&parsed, "rate"), Some(&Value::Number(1.5)));
}

#[test]
fn parses_full_skill_md_example_from_spec() {
    let parsed = parse_frontmatter(
        "---\nname: gmail\nversion: 1.0.0\ndescription: Gmail integration\nauthor: okandemirel\nrequires:\n  bins: [\"node\"]\n  env: [\"GMAIL_CLIENT_ID\", \"GMAIL_CLIENT_SECRET\"]\ncapabilities: [\"email.read\", \"email.send\"]\n---\n# Gmail Skill\nDocumentation here...",
    );
    assert_eq!(text(&parsed, "name"), Some(&string("gmail")));
    assert_eq!(text(&parsed, "version"), Some(&string("1.0.0")));
    assert_eq!(
        text(&parsed, "description"),
        Some(&string("Gmail integration"))
    );
    assert_eq!(text(&parsed, "author"), Some(&string("okandemirel")));
    assert_eq!(
        member(&parsed, "requires", "bins"),
        Some(strings(&["node"]))
    );
    assert_eq!(
        member(&parsed, "requires", "env"),
        Some(strings(&["GMAIL_CLIENT_ID", "GMAIL_CLIENT_SECRET"]))
    );
    assert_eq!(
        text(&parsed, "capabilities"),
        Some(&strings(&["email.read", "email.send"]))
    );
    assert_eq!(parsed.content, "# Gmail Skill\nDocumentation here...");
}

#[test]
fn handles_missing_closing_fence() {
    let raw = "---\nname: broken\nno closing fence here";
    let parsed = parse_frontmatter(raw);
    assert_eq!(parsed.data, Object::new());
    assert_eq!(parsed.content, raw);
}

#[test]
fn handles_empty_string_input() {
    let parsed = parse_frontmatter("");
    assert_eq!(parsed.data, Object::new());
    assert_eq!(parsed.content, "");
}

#[test]
fn handles_nested_object_followed_by_top_level_key() {
    let parsed = parse_frontmatter(
        "---\nrequires:\n  bins: [\"git\", \"node\"]\n  skills: [\"core\"]\nhomepage: https://example.com\n---\n",
    );
    assert_eq!(
        member(&parsed, "requires", "bins"),
        Some(strings(&["git", "node"]))
    );
    assert_eq!(
        member(&parsed, "requires", "skills"),
        Some(strings(&["core"]))
    );
    assert_eq!(
        text(&parsed, "homepage"),
        Some(&string("https://example.com"))
    );
}

#[test]
fn skips_blank_lines_inside_frontmatter() {
    let parsed = parse_frontmatter("---\nname: test\n\nversion: 2.0.0\n---\n");
    assert_eq!(text(&parsed, "name"), Some(&string("test")));
    assert_eq!(text(&parsed, "version"), Some(&string("2.0.0")));
}
