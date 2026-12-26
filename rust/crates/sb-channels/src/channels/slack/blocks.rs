//! `channels/slack/blocks.ts`: the Block Kit layouts the channel and its commands use.

use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::jsre::{RegExp, replace};

use super::formatters::escape_slack_text;

const MAX_BLOCKS_PER_MESSAGE: usize = 50;
/// Slack's limit on a section block's text.
const SLACK_SECTION_TEXT_MAX: usize = 3000;

/// An object of these members, in this order; an `Undefined` one is left in, as a JavaScript
/// object holds it (every writer of JSON drops it).
pub(super) fn object<const N: usize>(members: [(&str, Value); N]) -> Value {
    let mut out = Object::new();
    for (key, value) in members {
        out.insert(key, value);
    }
    Value::Object(out)
}

fn text_object(kind: &str, text: impl Into<Value>) -> Value {
    object([("type", kind.into()), ("text", text.into())])
}

fn plain_emoji(text: impl Into<Value>) -> Value {
    object([
        ("type", "plain_text".into()),
        ("text", text.into()),
        ("emoji", true.into()),
    ])
}

fn section(text: impl Into<Value>) -> Value {
    object([
        ("type", "section".into()),
        ("text", text_object("mrkdwn", text)),
    ])
}

fn divider() -> Value {
    object([("type", "divider".into())])
}

fn context(text: impl Into<Value>) -> Value {
    object([
        ("type", "context".into()),
        ("elements", Value::Array(vec![text_object("mrkdwn", text)])),
    ])
}

/// `createHelpBlocks`, `botName` being "Strada Brain" unless given.
pub fn create_help_blocks(bot_name: &str) -> Vec<Value> {
    let mention: String = sb_js::to_lower_case(bot_name)
        .chars()
        .map(|c| if sb_js::is_js_space(c) { '-' } else { c })
        .collect();
    vec![
        object([
            ("type", "header".into()),
            (
                "text",
                plain_emoji(format!("🧠 {bot_name} - Unity Development Assistant")),
            ),
        ]),
        section(
            "I'm your AI-powered assistant for Strada.Core Unity projects. Here's what I can do:",
        ),
        divider(),
        section(
            "*📁 File Operations*\n• Read, write, and edit C# files\n• Search with glob patterns and grep\n• List directories and analyze code",
        ),
        section(
            "*🏗️ Strada.Core Generation*\n• Create modules, components, mediators\n• Generate systems and service locators\n• Analyze project structure",
        ),
        section(
            "*🔍 Code Intelligence*\n• Search codebase with RAG\n• Code quality analysis\n• Git operations and diff viewing",
        ),
        divider(),
        context(format!(
            "💡 *Tip:* Mention me with `@{mention}` or use slash commands"
        )),
    ]
}

/// `classifyOptionStyle`.
fn classify_option_style(option: &JsString) -> Option<&'static str> {
    let trimmed = JsString::from_units(sb_js::trim_units(option.units()).to_vec());
    let normalized: Vec<u16> = sb_js::to_lower_case(&trimmed.to_string_lossy())
        .encode_utf16()
        .collect();
    #[allow(clippy::unwrap_used)]
    let matches = |source: &str| RegExp::from_str(source, "").unwrap().test(&normalized);
    if matches(r"^(yes|approve|confirm|accept|ok|okay|allow|proceed|continue)\b") {
        return Some("primary");
    }
    if matches(r"^(no|deny|reject|cancel|decline|abort|stop)\b") {
        return Some("danger");
    }
    None
}

/// `createConfirmationBlocks`: a section for the question, one for the details, one button per
/// option.
pub fn create_confirmation_blocks(
    question: &JsString,
    details: Option<&JsString>,
    action_id_prefix: &str,
    options: &[JsString],
) -> Vec<Value> {
    let mut first = JsString::from("*");
    first.push(&fit_escaped_markdown(question, SLACK_SECTION_TEXT_MAX - 2));
    first.push_str("*");
    let mut blocks = vec![section(first)];

    if let Some(details) = details.filter(|d| !d.is_empty()) {
        let mut body = JsString::from("\n");
        body.push(&fit_escaped_markdown(details, SLACK_SECTION_TEXT_MAX - 2));
        body.push_str("\n");
        blocks.push(section(body));
    }

    let elements = options
        .iter()
        .take(25)
        .enumerate()
        .map(|(index, option)| {
            let mut button = Object::new();
            button.insert("type", "button");
            button.insert("text", plain_emoji(option.substring(0, Some(75))));
            button.insert("value", option.clone());
            button.insert("action_id", format!("{action_id_prefix}_opt{index}"));
            if let Some(style) = classify_option_style(option) {
                button.insert("style", style);
            }
            Value::Object(button)
        })
        .collect();

    blocks.push(object([
        ("type", "actions".into()),
        ("elements", Value::Array(elements)),
    ]));
    blocks
}

/// `createProcessingBlock`.
pub fn create_processing_block(operation: &JsString) -> Vec<Value> {
    let mut text = JsString::from("⏳ *Processing*\n");
    text.push(&escape_slack_text(operation));
    text.push_str("...");
    vec![section(text)]
}

/// `createStreamingBlock`.
pub fn create_streaming_block(text: &JsString) -> Vec<Value> {
    let escaped = escape_slack_text(&text.substring(0, Some(2900)));
    let shown = if escaped.is_empty() {
        JsString::from("⏳ Thinking...")
    } else {
        escaped
    };
    vec![section(shown), context("🔄 *Streaming...*")]
}

/// `createModalView`.
pub fn create_modal_view(
    title: &JsString,
    blocks: Vec<Value>,
    submit_text: Option<&JsString>,
    callback_id: &JsString,
) -> Value {
    let submit = submit_text.map_or_else(|| JsString::from("Submit"), Clone::clone);
    object([
        ("type", "modal".into()),
        ("callback_id", callback_id.clone().into()),
        (
            "title",
            text_object("plain_text", title.substring(0, Some(24))),
        ),
        ("blocks", Value::Array(truncate_blocks(blocks))),
        ("submit", text_object("plain_text", submit)),
        ("close", text_object("plain_text", "Cancel")),
    ])
}

/// `createTextInput`.
pub fn create_text_input(
    block_id: &JsString,
    label: &JsString,
    placeholder: Option<&JsString>,
    multiline: bool,
    initial_value: Option<&JsString>,
    required: bool,
) -> Value {
    let mut action_id = block_id.clone();
    action_id.push_str("_input");
    let placeholder = placeholder
        .filter(|p| !p.is_empty())
        .map_or(Value::Undefined, |p| {
            text_object("plain_text", p.substring(0, Some(100)))
        });
    object([
        ("type", "input".into()),
        ("block_id", block_id.clone().into()),
        (
            "element",
            object([
                ("type", "plain_text_input".into()),
                ("action_id", action_id.into()),
                ("placeholder", placeholder),
                (
                    "initial_value",
                    initial_value.map_or(Value::Undefined, |v| v.clone().into()),
                ),
                ("multiline", multiline.into()),
            ]),
        ),
        (
            "label",
            text_object("plain_text", label.substring(0, Some(80))),
        ),
        ("optional", (!required).into()),
    ])
}

/// `fitEscapedMarkdown`: escapes, then cuts the escaped form to at most `max` units with an
/// ellipsis, never through an entity or a surrogate pair.
fn fit_escaped_markdown(text: &JsString, max: usize) -> JsString {
    let escaped = escape_slack_text(text);
    if escaped.len() <= max {
        return escaped;
    }
    let head = escaped.slice(0, Some(max as i64 - 1));
    #[allow(clippy::unwrap_used)]
    let mut entity = RegExp::from_str("&[a-z]*$", "").unwrap();
    let mut cut = replace(head.units(), &mut entity, &[]);
    if matches!(cut.last(), Some(0xd800..=0xdbff)) {
        cut.pop();
    }
    let mut out = JsString::from_units(cut);
    out.push_str("…");
    out
}

/// `truncateBlocks`.
fn truncate_blocks(mut blocks: Vec<Value>) -> Vec<Value> {
    blocks.truncate(MAX_BLOCKS_PER_MESSAGE);
    blocks
}

/// `splitLongText`, `maxLength` being 2900 in the channel.
pub fn split_long_text(text: &JsString, max_length: usize) -> Vec<JsString> {
    let mut chunks = Vec::new();
    let mut remaining = text.clone();
    while !remaining.is_empty() {
        if remaining.len() <= max_length {
            chunks.push(remaining);
            break;
        }
        let at = |needle: &str| remaining.last_index_of(&needle.into(), Some(max_length));
        let found = at("\n\n").or_else(|| at("\n"));
        let break_point = match found {
            Some(point) if point as f64 >= max_length as f64 * 0.5 => point,
            _ => max_length,
        };
        chunks.push(remaining.substring(0, Some(break_point as i64)));
        let rest = remaining.substring(break_point as i64, None);
        remaining = JsString::from_units(sb_js::trim_units(rest.units()).to_vec());
    }
    chunks
}
