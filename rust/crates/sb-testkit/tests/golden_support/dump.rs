//! What a run left, in the shape `record-setup.ts` writes of the original's runs.

use std::path::Path;

use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, MessageContent, ToolCall, ToolDefinition, UserContent,
};
use sb_contracts::tasks::types::Task;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_records::tasks::test_verdict::test_verdict_value;
use sb_testkit::tests::helpers::golden_run_harness::GoldenOutcome;

pub fn object<const N: usize>(entries: [(&str, Value); N]) -> Value {
    let mut out = Object::new();
    for (key, value) in entries {
        // As `JSON.stringify` does, a member with no value is left out.
        if !matches!(value, Value::Undefined) {
            out.insert(key, value);
        }
    }
    Value::Object(out)
}

pub fn maybe<T: Into<Value>>(value: Option<T>) -> Value {
    value.map_or(Value::Undefined, Into::into)
}

fn text(value: &JsString) -> Value {
    Value::String(value.clone())
}

fn list<T>(items: impl IntoIterator<Item = T>, each: impl Fn(T) -> Value) -> Value {
    Value::Array(items.into_iter().map(each).collect())
}

fn block(block: &MessageContent) -> Value {
    match block {
        MessageContent::Text { text: t } => object([("type", "text".into()), ("text", text(t))]),
        MessageContent::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => object([
            ("type", "tool_result".into()),
            ("tool_use_id", tool_use_id.clone()),
            ("content", text(content)),
            ("is_error", maybe(*is_error)),
        ]),
        MessageContent::ToolUse { id, name, input } => object([
            ("type", "tool_use".into()),
            ("id", id.clone()),
            ("name", name.as_str().into()),
            ("input", input.clone()),
        ]),
        MessageContent::Image { .. } => object([("type", "image".into())]),
    }
}

fn tool_call(call: &ToolCall) -> Value {
    object([
        ("id", call.id.clone()),
        ("name", call.name.as_str().into()),
        ("input", call.input.clone()),
        (
            "providerMetadata",
            maybe(call.provider_metadata.clone().map(Value::Object)),
        ),
    ])
}

fn message(message: &ConversationMessage) -> Value {
    match message {
        ConversationMessage::User(user) => {
            let content = match &user.content {
                UserContent::Text(t) => text(t),
                UserContent::Blocks(blocks) => list(blocks, block),
            };
            object([("role", "user".into()), ("content", content)])
        }
        ConversationMessage::Assistant(assistant) => object([
            ("role", "assistant".into()),
            ("content", text(&assistant.content)),
            (
                "tool_calls",
                maybe(assistant.tool_calls.as_ref().map(|c| list(c, tool_call))),
            ),
        ]),
    }
}

/// The members in the order the original's task store builds them.
fn task(t: &Task) -> Value {
    let progress = list(&t.progress, |p| {
        object([
            ("timestamp", p.timestamp.into()),
            ("message", text(&p.message)),
        ])
    });
    object([
        ("id", t.id.as_str().into()),
        ("chatId", t.chat_id.as_str().into()),
        ("channelType", t.channel_type.as_str().into()),
        ("conversationId", maybe(t.conversation_id.as_deref())),
        ("userId", maybe(t.user_id.as_deref())),
        ("goalRootId", maybe(t.goal_root_id.as_deref())),
        ("title", text(&t.title)),
        ("status", t.status.as_str().into()),
        ("prompt", text(&t.prompt)),
        ("result", maybe(t.result.clone())),
        ("error", maybe(t.error.clone())),
        ("progress", progress),
        ("createdAt", t.created_at.into()),
        ("updatedAt", t.updated_at.into()),
        ("completedAt", maybe(t.completed_at)),
        ("parentId", maybe(t.parent_id.as_deref())),
        ("origin", maybe(t.origin.map(|o| o.as_str()))),
        ("forceSharedPlanning", maybe(t.force_shared_planning)),
        (
            "verification",
            maybe(t.verification.as_ref().map(test_verdict_value)),
        ),
    ])
}

/// Every file under `folder`, as `/`-separated paths relative to it.
fn walk(folder: &Path, under: &str, found: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(folder.join(under)) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = if under.is_empty() {
            name
        } else {
            format!("{under}/{name}")
        };
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            walk(folder, &path, found);
        } else {
            found.push(path);
        }
    }
}

fn all_files(folder: &Path) -> Vec<String> {
    let mut found = Vec::new();
    walk(folder, "", &mut found);
    found.sort();
    found
}

const TEXT: [&str; 10] = [
    ".md", ".txt", ".json", ".jsonl", ".cs", ".ts", ".js", ".yml", ".yaml", ".log",
];

fn files(folder: &Path) -> Value {
    let mut out = Object::new();
    for name in all_files(folder) {
        let path = folder.join(&name);
        let small = std::fs::metadata(&path).is_ok_and(|m| m.len() < 200_000);
        let content = if small && TEXT.iter().any(|end| name.ends_with(end)) {
            JsString::from(String::from_utf8_lossy(&std::fs::read(&path).unwrap()).as_ref())
        } else {
            JsString::from("<binary>")
        };
        out.insert(name.as_str(), Value::String(content));
    }
    Value::Object(out)
}

fn cell(value: rusqlite::types::ValueRef<'_>) -> Value {
    use rusqlite::types::ValueRef;
    match value {
        ValueRef::Null => Value::Null,
        #[allow(clippy::cast_precision_loss)]
        ValueRef::Integer(n) => Value::Number(n as f64),
        ValueRef::Real(n) => Value::Number(n),
        ValueRef::Text(t) => Value::from(String::from_utf8_lossy(t).as_ref()),
        ValueRef::Blob(_) => "<blob>".into(),
    }
}

fn rows(db: &rusqlite::Connection, table: &str) -> rusqlite::Result<Vec<Value>> {
    let mut statement = db.prepare(&format!("SELECT * FROM \"{table}\""))?;
    let names: Vec<String> = statement
        .column_names()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let found = statement.query_map([], |row| {
        let mut out = Object::new();
        for (at, name) in names.iter().enumerate() {
            out.insert(name.as_str(), cell(row.get_ref(at)?));
        }
        Ok(Value::Object(out))
    })?;
    found.collect()
}

fn databases(folder: &Path) -> Value {
    let mut out = Object::new();
    for name in all_files(folder) {
        if !(name.ends_with(".db") || name.ends_with(".sqlite")) {
            continue;
        }
        let db = rusqlite::Connection::open_with_flags(
            folder.join(&name),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let tables: Vec<String> = db
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let mut held = Object::new();
        for table in tables {
            let read = rows(&db, &table).unwrap_or_else(|error| {
                vec![Value::from(format!("<unreadable: {error}>").as_str())]
            });
            held.insert(table.as_str(), Value::Array(read));
        }
        out.insert(name.as_str(), Value::Object(held));
    }
    Value::Object(out)
}

/// The run `name` of the test `test`, unmasked.
pub fn dump(name: &str, outcome: &GoldenOutcome) -> Value {
    let strings = |items: &[String]| list(items, |s| Value::from(s.as_str()));
    let project = Path::new(&outcome.project);
    let memory = project.with_file_name("memory");
    let calls = list(&outcome.calls, |call| {
        object([
            ("seat", call.seat.as_str().into()),
            ("systemPrompt", text(&call.system_prompt)),
            ("messages", list(&call.messages, message)),
            ("tools", list(&call.tools, |t| t.name.as_str().into())),
        ])
    });
    let delivered = list(&outcome.delivered, |m| {
        object([
            ("chatId", m.chat_id.as_str().into()),
            ("format", m.format.into()),
            ("text", text(&m.text)),
        ])
    });
    let tool_results = list(&outcome.tool_results, |r| {
        object([
            ("toolCallId", r.tool_call_id.clone()),
            ("name", r.name.as_str().into()),
            ("content", text(&r.content)),
            ("isError", r.is_error.into()),
        ])
    });
    let logged = list(&outcome.logged, |line| {
        object([
            ("level", line.level.into()),
            ("message", line.message.as_str().into()),
            ("meta", Value::Object(line.meta.clone())),
        ])
    });
    object([
        ("name", name.into()),
        ("served", strings(&outcome.served)),
        ("violations", list(&outcome.violations, text)),
        ("calls", calls),
        ("delivered", delivered),
        ("toolResults", tool_results),
        ("tasks", list(&outcome.tasks, task)),
        ("logged", logged),
        ("strayEntries", strings(&outcome.stray_entries)),
        ("project", files(project)),
        ("memory", files(&memory)),
        ("leases", files(Path::new(&outcome.lease_root))),
        ("databases", databases(&memory)),
    ])
}

/// `JSON.stringify(call.tools)`.
pub fn tools_json(tools: &[ToolDefinition]) -> String {
    let all = list(tools, |t| {
        object([
            ("name", t.name.as_str().into()),
            ("description", t.description.as_str().into()),
            ("input_schema", Value::Object(t.input_schema.clone())),
        ])
    });
    sb_js::json::stringify(&all).unwrap()
}

/// `JSON.stringify(call.messages)`, without the session's markers.
pub fn messages_json(messages: &[ConversationMessage]) -> String {
    sb_js::json::stringify(&list(messages, message)).unwrap()
}
