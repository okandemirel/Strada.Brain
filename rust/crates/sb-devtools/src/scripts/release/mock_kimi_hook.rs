//! `scripts/release/mock-kimi-hook.mjs`: the scripted provider of the CLI release smoke.
//!
//! The original replaces `fetch` inside the process under test. Here what answers a request is
//! [`mock_fetch`], served on a loopback port by [`MockServer`]; the child loads [`SHIM`], which
//! hands every `fetch` to that server and does what the answer says.

use std::fs::OpenOptions;
use std::io::{self, Write};

use sb_js::json::{self, Object, Value};
use sb_js::jsre::RegExp;
use sb_js::{DepthGuard, ErrorKind, JsError, JsString};
use sb_replay::sink::{Body, Reply, Request, Sink};

/// The preload that stands in for `globalThis.fetch = mockFetch`.
pub const SHIM: &str = include_str!("mock_fetch_shim.mjs");

/// The project check the PAOR scenario runs.
pub const PAOR_VERIFY_COMMAND: &str = "npm test";

/// The first line of the turn context the agent loop sends after the history.
pub const TURN_CONTEXT_HEADER: &str = "[Turn context from Strada Brain, rebuilt for this call: the current phase, plan, role and run state. It is not a message from the user.]";

/// Width of the vectors a model returns.
const EMBEDDING_DIMENSIONS: [(&str, f64); 3] = [
    ("text-embedding-v3", 1024.0),
    ("text-embedding-3-small", 1536.0),
    ("text-embedding-3-large", 3072.0),
];

/// The names every object inherits, which a lookup by a model's name finds as well.
const OBJECT_MEMBERS: [&str; 12] = [
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
    "__proto__",
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
];

/// What `fetch` was called with: the URL, and the body when it was a string.
pub struct FetchCall<'a> {
    pub url: &'a str,
    pub body: Option<&'a str>,
}

/// What `fetch` does with the call.
#[derive(Debug, PartialEq)]
pub enum Answer {
    Respond {
        status: u16,
        headers: Vec<(&'static str, &'static str)>,
        body: String,
    },
    /// The process's own `fetch` answers: loopback stays reachable.
    PassThrough,
    /// `fetch` rejects with a `TypeError`.
    Reject {
        message: String,
        cause: Option<String>,
    },
}

fn thrown(kind: ErrorKind, message: &str) -> JsError {
    JsError {
        kind,
        message: message.to_owned(),
    }
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn js(text: &str) -> JsString {
    JsString::from_units(units(text))
}

fn object<const N: usize>(properties: [(&str, Value); N]) -> Object {
    let mut object = Object::default();
    for (key, value) in properties {
        object.insert(js(key), value);
    }
    object
}

fn record<const N: usize>(properties: [(&str, Value); N]) -> Value {
    Value::Object(object(properties))
}

fn stringify(value: &Value) -> Result<String, JsError> {
    json::stringify(value)
}

/// `s.toLowerCase()` of a string that may hold half a pair.
fn lower(text: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(text.len());
    let mut run = String::new();
    for unit in char::decode_utf16(text.iter().copied()) {
        match unit {
            Ok(c) => run.push(c),
            Err(lone) => {
                out.extend(sb_js::to_lower_case(&run).encode_utf16());
                run.clear();
                out.push(lone.unpaired_surrogate());
            }
        }
    }
    out.extend(sb_js::to_lower_case(&run).encode_utf16());
    out
}

fn find(hay: &[u16], needle: &str) -> Option<usize> {
    let needle = units(needle);
    if needle.is_empty() {
        return Some(0);
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

fn includes(hay: &[u16], needle: &str) -> bool {
    find(hay, needle).is_some()
}

fn trimmed(text: &[u16]) -> Vec<u16> {
    sb_js::trim_units(text).to_vec()
}

fn role_is(message: &Value, role: &str) -> bool {
    message
        .get("role")
        .and_then(Value::as_str)
        .is_some_and(|r| r.units() == units(role))
}

/// The text of a message's content.
fn extract_text(content: Option<&Value>) -> Vec<u16> {
    match content {
        Some(Value::String(s)) => s.units().to_vec(),
        Some(Value::Array(parts)) => {
            let texts: Vec<&[u16]> = parts
                .iter()
                .filter(|part| {
                    part.get("type")
                        .and_then(Value::as_str)
                        .is_some_and(|t| t.units() == units("text"))
                })
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .map(JsString::units)
                .collect();
            texts.join(&u16::from(b' '))
        }
        _ => Vec::new(),
    }
}

fn system_prompt(messages: &[Value]) -> Vec<u16> {
    let system = messages.iter().find(|m| role_is(m, "system"));
    extract_text(system.and_then(|m| m.get("content")))
}

/// What was said before the turn context, and the context itself.
fn split_turn_context(text: &[u16]) -> (&[u16], &[u16]) {
    match find(text, TURN_CONTEXT_HEADER) {
        Some(at) => text.split_at(at),
        None => (text, &[]),
    }
}

fn last_user_text(messages: &[Value]) -> Vec<u16> {
    for message in messages.iter().rev() {
        if role_is(message, "user") {
            let text = extract_text(message.get("content"));
            let (said, context) = split_turn_context(&text);
            if !context.is_empty() && sb_js::trim_units(said).is_empty() {
                continue;
            }
            return trimmed(said);
        }
    }
    Vec::new()
}

fn turn_context(messages: &[Value]) -> Vec<u16> {
    let Some(last) = messages.iter().rfind(|m| role_is(m, "user")) else {
        return Vec::new();
    };
    let text = extract_text(last.get("content"));
    split_turn_context(&text).1.to_vec()
}

fn last_tool_result(messages: &[Value]) -> Vec<u16> {
    match messages.iter().rfind(|m| role_is(m, "tool")) {
        Some(message) => match message.get("content") {
            Some(Value::String(s)) => trimmed(s.units()),
            _ => Vec::new(),
        },
        None => Vec::new(),
    }
}

fn tool_results(messages: &[Value]) -> Vec<Vec<u16>> {
    messages
        .iter()
        .filter(|m| role_is(m, "tool"))
        .map(|m| lower(&extract_text(m.get("content"))))
        .collect()
}

fn conversation_text(messages: &[Value]) -> Vec<u16> {
    let texts: Vec<Vec<u16>> = messages
        .iter()
        .map(|m| extract_text(m.get("content")))
        .filter(|t| !t.is_empty())
        .collect();
    texts.join(&u16::from(b'\n'))
}

/// A tool call: its id, its name and its input.
type Call = (String, &'static str, Value);

struct Completion {
    text: Vec<u16>,
    tool_calls: Vec<Call>,
}

fn say(text: &str) -> Completion {
    said(units(text))
}

fn said(text: Vec<u16>) -> Completion {
    Completion {
        text,
        tool_calls: Vec::new(),
    }
}

fn call_tool<const N: usize>(
    text: &str,
    id: &str,
    name: &'static str,
    input: [(&str, &str); N],
) -> Completion {
    let mut arguments = Object::default();
    for (key, value) in input {
        arguments.insert(js(key), Value::from(value));
    }
    Completion {
        text: units(text),
        tool_calls: vec![(id.to_owned(), name, Value::Object(arguments))],
    }
}

fn group(text: &[u16], pattern: &str, flags: &str) -> Result<Option<Vec<u16>>, JsError> {
    let mut re = RegExp::from_str(pattern, flags)?;
    Ok(re
        .exec(text)
        .and_then(|m| m.group(text, 1).map(<[u16]>::to_vec)))
}

fn synthesis_result(normalized: &[u16]) -> Result<Option<Vec<u16>>, JsError> {
    if !includes(
        normalized,
        "create the final user-facing response for this completed decomposed task.",
    ) {
        return Ok(None);
    }
    let literal = group(
        normalized,
        r#"original user request:\n[\s\S]*?reply with only:\s*"([^"\n]+)""#,
        "i",
    )?;
    if let Some(literal) = literal.filter(|l| !l.is_empty()) {
        return Ok(Some(literal));
    }
    let verified = group(
        normalized,
        r"verified sub-goal outcomes:\n([\s\S]*?)\n\nraw sub-goal draft:",
        "i",
    )?;
    let Some(verified) = verified.filter(|v| !v.is_empty()) else {
        return Ok(Some(units("mock ok")));
    };
    let last = verified
        .split(|u| *u == u16::from(b'\n'))
        .map(sb_js::trim_units)
        .filter(|line| line.starts_with(&units("- [ok] ")))
        .rev()
        .find_map(|line| {
            let separator = sb_js::last_index_of_units(line, &units(": "), None)?;
            line.get(separator + 2..).map(trimmed)
        });
    Ok(Some(last.unwrap_or_else(|| units("mock ok"))))
}

/// The answer the script gives to a conversation.
fn script(messages: &[Value]) -> Result<Completion, JsError> {
    let system = system_prompt(messages);
    let user = last_user_text(messages);
    let tool = last_tool_result(messages);
    let conversation = lower(&conversation_text(messages));
    let normalized = lower(&user);
    let normalized_system = lower(&system);
    let mut phase = system.clone();
    phase.push(u16::from(b'\n'));
    phase.extend(turn_context(messages));
    let phase = lower(&phase);
    let normalized_tool = lower(&tool);
    let remembered = group(&system, r"^Name:\s*(.+)$", "m")?.map(|t| trimmed(&t));
    let assistant = group(
        &system,
        r#"^Assistant Identity:\s+When referring to yourself, use the name "(.+?)"\.$"#,
        "m",
    )?
    .map(|t| trimmed(&t));
    let format =
        group(&system, r"^Response Format Instruction:\s*(.+)$", "m")?.map(|t| trimmed(&t));

    if let Some(synthesis) = synthesis_result(&normalized)?.filter(|s| !s.is_empty()) {
        return Ok(said(synthesis));
    }
    if includes(&normalized, "decompose this task into sub-goals:") {
        return Ok(say("No decomposition: this is a single task."));
    }
    if includes(&normalized_system, "shell safety arbiter") {
        let verdict = record([
            ("decision", "approve".into()),
            ("reason", "Bounded project check.".into()),
            ("taskAligned", true.into()),
            ("bounded", true.into()),
        ]);
        return Ok(say(&stringify(&verdict)?));
    }
    if includes(&normalized, "review this supervisor worker result") {
        let verdict = record([("verdict", "approve".into())]);
        return Ok(say(&stringify(&verdict)?));
    }
    if includes(&normalized, "my name is codextester") {
        return Ok(say("Nice to meet you, CodexTester."));
    }
    if includes(&normalized, "what is my name") {
        return Ok(match remembered.filter(|n| !n.is_empty()) {
            Some(name) => said([units("Your name is "), name, units(".")].concat()),
            None => say("I don't know your name yet."),
        });
    }
    if includes(&normalized, "adın atlas olsun") {
        return Ok(say("Preference update acknowledged."));
    }
    if includes(&normalized, "what assistant name should you use") {
        let both = assistant
            .filter(|n| !n.is_empty())
            .zip(format.filter(|f| !f.is_empty()));
        return Ok(match both {
            Some((name, format)) => {
                said([units("Assistant name: "), name, units(". Format: "), format].concat())
            }
            None => say("No assistant preferences found."),
        });
    }
    if includes(&normalized, "reply with only: \"atlas\"") {
        return Ok(say(
            "Atlas\nExtra details that should never reach the user.",
        ));
    }
    let one = includes(&normalized, "rapid message smoke part 1");
    let two = includes(&normalized, "rapid message smoke part 2");
    if one || two {
        return Ok(say(if one && two {
            "rapid batch ok"
        } else {
            "rapid batch incomplete"
        }));
    }
    if includes(&user, "Task: Summarize release risk in one sentence.") {
        if tool.is_empty() {
            return Ok(call_tool(
                "Looking at the level folder before judging the risk.",
                "tool-delegate-list",
                "list_directory",
                [("path", "Assets/Resources/Levels")],
            ));
        }
        return Ok(say(
            "Sub-agent analysis: release risk looks low for this smoke scenario.",
        ));
    }
    if includes(&normalized, "release-risk analysis") {
        if includes(&phase, "## plan phase") {
            return Ok(say("1. Delegate the release-risk analysis to a sub-agent."));
        }
        if tool.is_empty() {
            return Ok(call_tool(
                "Delegating the release-risk analysis now.",
                "tool-delegate",
                "delegate_analysis",
                [
                    ("task", "Summarize release risk in one sentence."),
                    ("context", "Focus on whether the launch looks safe."),
                ],
            ));
        }
        return Ok(said([units("Delegation complete. "), tool].concat()));
    }

    let listed = "contents of 'assets/resources/levels'";
    let asset = "file: assets/resources/levels/level_031.asset";
    if includes(&normalized, "analysis continuation smoke")
        || includes(&normalized, "[autonomy required]")
        || includes(&normalized_tool, listed)
        || includes(&normalized_tool, asset)
    {
        if includes(&normalized_tool, asset) {
            return Ok(say("analysis continuation ok"));
        }
        if includes(&normalized, "[autonomy required]") {
            return Ok(call_tool(
                "The directory check was not enough. Inspecting the concrete level asset now.",
                "tool-analysis-read",
                "file_read",
                [("path", "Assets/Resources/Levels/Level_031.asset")],
            ));
        }
        if includes(&normalized_tool, listed) {
            return Ok(say(
                "I checked the directory and Level_031 may still be wrong. What should I do next?",
            ));
        }
        return Ok(call_tool(
            "Starting with a directory-level inspection.",
            "tool-analysis-list",
            "list_directory",
            [("path", "Assets/Resources/Levels")],
        ));
    }

    if includes(&conversation, "paor recovery smoke")
        && let Some(step) = paor(messages, &conversation, &normalized, &phase)
    {
        return Ok(step);
    }

    if includes(&conversation, "provider fallback smoke") {
        return Ok(say("provider fallback ok"));
    }
    if includes(&normalized, "autonomy-proof.txt") && includes(&normalized, "file_write") {
        if includes(&phase, "## plan phase") {
            return Ok(say("1. Create Assets/autonomy-proof.txt with file_write."));
        }
        if tool.is_empty() {
            return Ok(call_tool(
                "Creating the smoke file now.",
                "tool-autonomy",
                "file_write",
                [
                    ("path", "Assets/autonomy-proof.txt"),
                    ("content", "autonomy ok\n"),
                ],
            ));
        }
        return Ok(say("Autonomy write completed."));
    }
    Ok(say("mock ok"))
}

/// The PAOR script, which reads its step from the tool results so far.
fn paor(
    messages: &[Value],
    conversation: &[u16],
    normalized: &[u16],
    phase: &[u16],
) -> Option<Completion> {
    let results = tool_results(messages);
    let failed_reads = results
        .iter()
        .filter(|r| includes(r, "file not found: assets/missing-proof.txt"))
        .count();
    let written = results
        .iter()
        .any(|r| includes(r, "file written: assets/paor-proof.txt"));
    let ran = format!("$ {PAOR_VERIFY_COMMAND}");
    let verified = results
        .iter()
        .any(|r| includes(r, &ran) && includes(r, "exit code: 0"));
    let reflecting =
        includes(normalized, "## reflection phase") || includes(phase, "## reflection phase");

    if reflecting {
        return Some(say(if written {
            "The proof file is written; the check still has to run.\n\n**CONTINUE**"
        } else {
            "The initial file-read approach failed twice because the target does not exist.\nI should switch strategies and create the proof file directly.\n\n**REPLAN**"
        }));
    }
    if includes(phase, "## replanning phase") && !written {
        return Some(say(&format!(
            "1. Stop retrying the missing file read.\n2. Create Assets/paor-proof.txt directly with the requested content.\n3. Verify the proof file with `{PAOR_VERIFY_COMMAND}` before concluding."
        )));
    }
    if includes(conversation, "please create a new plan.") && !written {
        return Some(call_tool(
            "Creating the proof file as the new plan says.",
            "tool-paor-write",
            "file_write",
            [("path", "Assets/paor-proof.txt"), ("content", "paor ok\n")],
        ));
    }
    if verified {
        return Some(say("PAOR recovery completed after replanning."));
    }
    if written {
        return Some(call_tool(
            "The proof file is written. Running the project's check now.",
            "tool-paor-verify",
            "shell_exec",
            [("command", PAOR_VERIFY_COMMAND)],
        ));
    }
    if failed_reads < 2 {
        return Some(call_tool(
            if failed_reads == 0 {
                "1. Inspect the expected proof target.\n2. Recover if the inspection fails.\n3. Produce the requested proof file."
            } else {
                "The read failed; trying the same target once more before changing approach."
            },
            &format!("tool-paor-read-{}", failed_reads + 1),
            "file_read",
            [("path", "Assets/missing-proof.txt")],
        ));
    }
    None
}

/// `buildChatCompletion`.
fn completion(answer: Completion, created: f64) -> Result<Value, JsError> {
    let mut calls = Vec::new();
    for (id, name, input) in answer.tool_calls {
        calls.push(record([
            ("id", id.into()),
            ("type", "function".into()),
            (
                "function",
                record([
                    ("name", name.into()),
                    ("arguments", stringify(&input)?.into()),
                ]),
            ),
        ]));
    }
    let content = if answer.text.is_empty() {
        Value::Null
    } else {
        Value::String(JsString::from_units(answer.text))
    };
    let finish = if calls.is_empty() {
        "stop"
    } else {
        "tool_calls"
    };
    let mut message = object([("role", "assistant".into()), ("content", content)]);
    if !calls.is_empty() {
        message.insert(js("tool_calls"), Value::Array(calls));
    }
    Ok(record([
        ("id", "chatcmpl-smoke".into()),
        ("object", "chat.completion".into()),
        ("created", Value::Number(created)),
        ("model", "kimi-for-coding".into()),
        (
            "choices",
            Value::Array(vec![record([
                ("index", Value::Number(0.0)),
                ("message", Value::Object(message)),
                ("finish_reason", finish.into()),
            ])]),
        ),
        (
            "usage",
            record([
                ("prompt_tokens", Value::Number(100.0)),
                ("completion_tokens", Value::Number(50.0)),
                ("total_tokens", Value::Number(150.0)),
            ]),
        ),
    ]))
}

/// The same completion as an OpenAI-compatible SSE stream.
fn stream_body(completion: &Value) -> Result<String, JsError> {
    let field = |key: &str| completion.get(key).cloned().unwrap_or(Value::Undefined);
    let chunk = |choices: Vec<Value>, usage: Option<Value>| {
        let mut chunk = object([
            ("id", field("id")),
            ("object", "chat.completion.chunk".into()),
            ("created", field("created")),
            ("model", field("model")),
            ("choices", Value::Array(choices)),
        ]);
        if let Some(usage) = usage {
            chunk.insert(js("usage"), usage);
        }
        Value::Object(chunk)
    };
    let choice = completion
        .get("choices")
        .and_then(Value::as_array)
        .and_then(<[Value]>::first);
    let message = choice.and_then(|c| c.get("message"));
    let finish = choice
        .and_then(|c| c.get("finish_reason"))
        .cloned()
        .unwrap_or(Value::Undefined);
    let delta = |value: Value| {
        chunk(
            vec![record([
                ("index", Value::Number(0.0)),
                ("delta", value),
                ("finish_reason", Value::Null),
            ])],
            None,
        )
    };

    let mut chunks = vec![delta(record([
        ("role", "assistant".into()),
        ("content", "".into()),
    ]))];
    let text = message
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .map(|s| s.units().to_vec())
        .unwrap_or_default();
    let (first, second) = text.split_at(text.len().div_ceil(2));
    for part in [first, second] {
        if !part.is_empty() {
            let content = Value::String(JsString::from_units(part.to_vec()));
            chunks.push(delta(record([("content", content)])));
        }
    }
    let calls = message
        .and_then(|m| m.get("tool_calls"))
        .and_then(Value::as_array)
        .unwrap_or_default();
    for (index, call) in calls.iter().enumerate() {
        let function = |key: &str| {
            call.get("function")
                .and_then(|f| f.get(key))
                .cloned()
                .unwrap_or(Value::Undefined)
        };
        chunks.push(delta(record([(
            "tool_calls",
            Value::Array(vec![record([
                ("index", Value::Number(index as f64)),
                ("id", call.get("id").cloned().unwrap_or(Value::Undefined)),
                ("type", "function".into()),
                (
                    "function",
                    record([
                        ("name", function("name")),
                        ("arguments", function("arguments")),
                    ]),
                ),
            ])]),
        )])));
    }
    chunks.push(chunk(
        vec![record([
            ("index", Value::Number(0.0)),
            ("delta", Value::Object(Object::default())),
            ("finish_reason", finish),
        ])],
        None,
    ));
    chunks.push(chunk(Vec::new(), Some(field("usage"))));

    let mut body = String::new();
    for chunk in &chunks {
        body.push_str("data: ");
        body.push_str(&stringify(chunk)?);
        body.push_str("\n\n");
    }
    body.push_str("data: [DONE]\n\n");
    Ok(body)
}

/// One deterministic unit vector per input.
fn embedding_response(body: &Value) -> Result<(Value, usize), JsError> {
    let inputs: Vec<Value> = match body.get("input") {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::Null) | None => vec!["".into()],
        Some(other) => vec![other.clone()],
    };
    let model = body.get("model");
    let name = model.and_then(|m| match m {
        Value::String(s) => Some(s.to_string_lossy()),
        _ => None,
    });
    let dimensions = match body.get("dimensions").and_then(Value::as_number) {
        Some(n) if n.is_finite() && n.trunc() == n => Some(n),
        // `EMBEDDING_DIMENSIONS[model] ?? 1024`, which for an inherited member is no number.
        _ => match name.as_deref() {
            Some(name) if OBJECT_MEMBERS.contains(&name) => None,
            Some(name) => Some(
                EMBEDDING_DIMENSIONS
                    .iter()
                    .find(|(n, _)| *n == name)
                    .map_or(1024.0, |(_, d)| *d),
            ),
            None => Some(1024.0),
        },
    };
    // `new Array(x)` of no number is a list of that one thing.
    let length = match dimensions {
        Some(n) if !(0.0..=f64::from(1u32 << 24)).contains(&n) => {
            return Err(thrown(ErrorKind::RangeError, "Invalid array length"));
        }
        Some(n) => n as usize,
        None => 1,
    };
    let mut data = Vec::new();
    for (index, text) in inputs.iter().enumerate() {
        let mut vector = vec![0.0_f64; length];
        let value = match text {
            Value::String(s) => s.units().to_vec(),
            other => units(&sb_js::template_string(other, &mut DepthGuard::new(512))?),
        };
        for (i, unit) in value.iter().enumerate() {
            if let Some(at) = dimensions.filter(|d| *d > 0.0) {
                let at = (u64::from(*unit) + i as u64) % at as u64;
                if let Some(slot) = vector.get_mut(at as usize) {
                    *slot += 1.0;
                }
            }
        }
        let sum = vector.iter().fold(0.0, |sum, x| sum + x * x).sqrt();
        let norm = if sum > 0.0 { sum } else { 1.0 };
        data.push(record([
            ("object", "embedding".into()),
            ("index", Value::Number(index as f64)),
            (
                "embedding",
                Value::Array(vector.iter().map(|x| Value::Number(x / norm)).collect()),
            ),
        ]));
    }
    let count = data.len();
    let model = match model {
        Some(Value::Null) | None => "smoke-embedding".into(),
        Some(model) => model.clone(),
    };
    let response = record([
        ("object", "list".into()),
        ("data", Value::Array(data)),
        ("model", model),
        (
            "usage",
            record([
                ("prompt_tokens", Value::Number(inputs.len() as f64)),
                ("total_tokens", Value::Number(inputs.len() as f64)),
            ]),
        ),
    ]);
    Ok((response, count))
}

fn json_response(status: u16, payload: &Value) -> Result<Answer, JsError> {
    Ok(Answer::Respond {
        status,
        headers: vec![("content-type", "application/json")],
        body: stringify(payload)?,
    })
}

fn is_loopback(url: &str) -> bool {
    sb_js::whatwg_url::parse_url(url, None)
        .is_some_and(|url| matches!(url.hostname.as_str(), "localhost" | "127.0.0.1" | "[::1]"))
}

fn parsed_body(body: Option<&str>) -> Value {
    body.filter(|b| !b.is_empty())
        .and_then(|b| json::parse(b).ok())
        .unwrap_or_else(|| Value::Object(Object::default()))
}

/// `body.<key>` of a parsed body, which may be `null`.
fn member<'a>(body: &'a Value, key: &str) -> Result<Option<&'a Value>, JsError> {
    match body {
        Value::Null => Err(thrown(
            ErrorKind::TypeError,
            &format!("Cannot read properties of null (reading '{key}')"),
        )),
        _ => Ok(body.get(key)),
    }
}

fn chat(call: &FetchCall, now_ms: f64, log: &mut dyn FnMut(&Value)) -> Result<Answer, JsError> {
    let body = parsed_body(call.body);
    let given = member(&body, "messages")?.filter(|m| !matches!(m, Value::Null));
    // `getConversationText` maps over the messages, which only a list can.
    let messages = match given {
        None => &[][..],
        Some(Value::Array(messages)) => messages,
        Some(_) => {
            return Err(thrown(
                ErrorKind::TypeError,
                "messages.map is not a function",
            ));
        }
    };
    let user = JsString::from_units(last_user_text(messages));
    let in_fallback = includes(
        &lower(&conversation_text(messages)),
        "provider fallback smoke",
    );
    if call.url.contains("api.kimi.com") && in_fallback {
        log(&record([
            ("type", "chat-failure".into()),
            ("url", call.url.into()),
            ("lastUserText", user.into()),
            ("error", "503 Service Unavailable".into()),
        ]));
        let payload = record([(
            "error",
            record([
                ("message", "smoke: primary provider unavailable".into()),
                ("type", "server_error".into()),
            ]),
        )]);
        return json_response(503, &payload);
    }
    let response = completion(script(messages)?, (now_ms / 1000.0).floor())?;
    let stream = body.get("stream").and_then(Value::as_bool) == Some(true);
    log(&record([
        ("type", "chat".into()),
        ("url", call.url.into()),
        ("lastUserText", user.into()),
        (
            "lastToolResult",
            JsString::from_units(last_tool_result(messages)).into(),
        ),
        ("stream", stream.into()),
        ("response", response.clone()),
    ]));
    if stream {
        return Ok(Answer::Respond {
            status: 200,
            headers: vec![
                ("content-type", "text/event-stream"),
                ("cache-control", "no-cache"),
            ],
            body: stream_body(&response)?,
        });
    }
    json_response(200, &response)
}

fn answer(call: &FetchCall, now_ms: f64, log: &mut dyn FnMut(&Value)) -> Result<Answer, JsError> {
    let url = call.url;
    if url.contains("/api/tags") {
        return json_response(503, &record([("models", Value::Array(Vec::new()))]));
    }
    if url.contains("/models") {
        let response = record([
            ("object", "list".into()),
            (
                "data",
                Value::Array(vec![record([
                    ("id", "kimi-for-coding".into()),
                    ("object", "model".into()),
                ])]),
            ),
        ]);
        log(&record([
            ("type", "models".into()),
            ("url", url.into()),
            ("response", response.clone()),
        ]));
        return json_response(200, &response);
    }
    if url.contains("/chat/completions") {
        return chat(call, now_ms, log);
    }
    if url.contains("/embeddings") {
        let body = parsed_body(call.body);
        let (response, inputs) = embedding_response(&body)?;
        let model = member(&body, "model")?.cloned().unwrap_or(Value::Undefined);
        log(&record([
            ("type", "embeddings".into()),
            ("url", url.into()),
            ("model", model),
            ("inputs", Value::Number(inputs as f64)),
        ]));
        return json_response(200, &response);
    }
    if is_loopback(url) {
        return Ok(Answer::PassThrough);
    }
    log(&record([("type", "blocked".into()), ("url", url.into())]));
    Ok(Answer::Reject {
        message: "fetch failed".to_owned(),
        cause: Some(format!("release smoke is offline: {url}")),
    })
}

/// `mockFetch`. `log` takes each line of the provider log as it is written.
pub fn mock_fetch(call: &FetchCall, now_ms: f64, log: &mut dyn FnMut(&str)) -> Answer {
    let mut write = |entry: &Value| {
        if let Ok(line) = stringify(entry) {
            log(&format!("{line}\n"));
        }
    };
    answer(call, now_ms, &mut write).unwrap_or_else(|e| Answer::Reject {
        message: e.message,
        cause: None,
    })
}

/// The value of a header the shim percent-encodes.
fn header(request: &Request, name: &str) -> Option<String> {
    let text = request.header(name)?;
    sb_js::uri::decode_uri_component(&js(text))
        .ok()
        .map(|t| t.to_string_lossy())
}

fn reply(request: &Request) -> Reply {
    let url = header(request, "x-mock-url").unwrap_or_default();
    let log_path = header(request, "x-mock-log");
    let body = (request.header("x-mock-body") == Some("string"))
        .then(|| String::from_utf8_lossy(&request.body).into_owned());
    let call = FetchCall {
        url: &url,
        body: body.as_deref(),
    };
    let answer = mock_fetch(&call, date_now(), &mut |line| {
        // Best-effort logging only.
        if let Some(path) = log_path.as_deref().filter(|p| !p.is_empty())
            && let Ok(mut file) = OpenOptions::new().append(true).create(true).open(path)
        {
            let _ = file.write_all(line.as_bytes());
        }
    });
    let answered = |kind: &str, status: u16, headers: Vec<(&str, &str)>, body: String| {
        let mut all = vec![("x-mock".to_owned(), kind.to_owned())];
        all.extend(
            headers
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned())),
        );
        Reply {
            status,
            headers: all,
            body: Body::Whole(body.into_bytes()),
        }
    };
    match answer {
        Answer::Respond {
            status,
            headers,
            body,
        } => answered("respond", status, headers, body),
        Answer::PassThrough => answered("pass", 200, Vec::new(), String::new()),
        Answer::Reject { message, cause } => {
            let mut rejection = object([("message", message.into())]);
            if let Some(cause) = cause {
                rejection.insert(js("cause"), cause);
            }
            let body = stringify(&Value::Object(rejection)).unwrap_or_default();
            answered("reject", 200, Vec::new(), body)
        }
    }
}

/// `Date.now()`.
fn date_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_millis() as f64)
}

/// The mock on a free loopback port until dropped.
pub struct MockServer {
    sink: Sink,
}

impl MockServer {
    pub fn start() -> io::Result<MockServer> {
        let sink = Sink::start(Box::new(|request| Some(reply(request))))?;
        Ok(MockServer { sink })
    }

    /// `http://127.0.0.1:<port>`.
    pub fn origin(&self) -> String {
        self.sink.origin()
    }
}
