//! The entry objects: made from `memory.json`, and seen by the filters and by callers.

use sb_contracts::AppError;
use sb_contracts::memory::memory_interface::{
    AnalysisCategory, AnalysisFields, CommandFields, ConversationFields, ErrorFields, MemoryEntry,
    MemoryEntryBase, MemoryEntryBody, MemoryImportance, MemoryTaskStatus, NoteFields, NoteKind,
    ProjectFields, TaskFields,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};

use crate::memory::js_values::date_time;
use crate::memory::retrieval_filters::FilterableEntry;
use crate::memory::unified::agentdb_sqlite::{numeric, truthy};

/// `entry[name]`.
pub(super) fn get(entry: &Object, name: &str) -> Value {
    entry.get(name).cloned().unwrap_or(Value::Undefined)
}

pub(super) fn id_of(entry: &Object) -> String {
    text_of(&get(entry, "id"))
}

/// The entry's content, which is a text: the files are checked for it.
pub(super) fn content_of(entry: &Object) -> JsString {
    get(entry, "content").as_str().cloned().unwrap_or_default()
}

fn text_of(value: &Value) -> String {
    value
        .as_str()
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

/// The entry a stored record of `memory.json` becomes.
pub(super) fn loaded(record: &Value) -> Result<Object, AppError> {
    let of = |name: &str| record.get(name).cloned().unwrap_or(Value::Undefined);
    let coalesce = |name: &str, fallback: Value| match of(name) {
        Value::Null | Value::Undefined => fallback,
        value => value,
    };
    let mut entry = Object::new();
    entry.insert("id", of("id"));
    entry.insert("type", of("type"));
    entry.insert("content", of("content"));
    entry.insert("createdAt", Value::Number(date_time(&of("createdAt"))?));
    entry.insert("tags", of("tags"));
    entry.insert("importance", coalesce("importance", "medium".into()));
    entry.insert("accessCount", coalesce("accessCount", Value::Number(0.0)));
    let last_accessed = of("lastAccessedAt");
    let last_accessed = if truthy(&last_accessed) {
        Value::Number(date_time(&last_accessed)?)
    } else {
        Value::Undefined
    };
    entry.insert("lastAccessedAt", last_accessed);
    entry.insert("archived", coalesce("archived", Value::Bool(false)));
    entry.insert("metadata", Value::Object(Object::new()));
    // Ownership survives a reload for every type.
    for name in ["chatId", "userId", "projectId"] {
        if truthy(&of(name)) {
            entry.insert(name, of(name));
        }
    }
    if of("shared") == Value::Bool(true) {
        entry.insert("shared", Value::Bool(true));
    }

    let kind = of("type");
    match kind.as_str().map(JsString::to_string_lossy).as_deref() {
        Some("conversation") => {
            let chat = if truthy(&of("chatId")) {
                of("chatId")
            } else {
                "default".into()
            };
            entry.insert("chatId", chat);
            entry.insert("userMessage", of("content"));
        }
        Some("analysis") => {
            entry.insert("projectPath", "unknown");
            entry.insert("category", "structure");
            entry.insert("version", "1.0");
        }
        Some("note" | "insight") => {
            entry.insert("source", "user");
        }
        Some("error") => {
            entry.insert("errorCategory", "general");
            entry.insert("resolved", Value::Bool(false));
        }
        Some("command") => {
            entry.insert("command", of("content"));
            entry.insert("workingDirectory", ".");
            entry.insert("exitCode", Value::Number(0.0));
            entry.insert("success", Value::Bool(true));
        }
        Some("task") => {
            entry.insert("task", of("content"));
            entry.insert("status", "pending");
        }
        _ => {}
    }
    Ok(entry)
}

/// What the filters read of an entry. A member of another type than declared is kept as it is.
pub(super) fn filterable(entry: &Object) -> FilterableEntry {
    let mut kept = Object::new();
    let mut text = |name: &str| match get(entry, name) {
        Value::Undefined => None,
        Value::String(ref text) if String::from_utf16(text.units()).is_ok() => {
            Some(text.to_string_lossy())
        }
        ref other => {
            kept.insert(name, other.clone());
            // The member is there: the field only says so.
            Some(String::new())
        }
    };
    let entry_type = text("type");
    let chat_id = text("chatId");
    let user_id = text("userId");
    let project_id = text("projectId");
    let importance = text("importance").unwrap_or_default();
    let tags = get(entry, "tags");
    let texts: Option<Vec<JsString>> = tags
        .as_array()
        .and_then(|a| a.iter().map(|t| t.as_str().cloned()).collect());
    if texts.is_none() {
        kept.insert("tags", tags);
    }
    FilterableEntry {
        entry_type,
        tags: texts.unwrap_or_default(),
        importance,
        archived: truthy(&get(entry, "archived")),
        created_at: numeric(&get(entry, "createdAt")),
        chat_id,
        user_id,
        project_id,
        shared: (get(entry, "shared") == Value::Bool(true)).then_some(true),
        metadata: Object::new(),
        kept,
        ..FilterableEntry::default()
    }
}

struct Reading<'a> {
    entry: &'a Object,
    /// Members a typed field cannot hold.
    kept: Object,
}

impl Reading<'_> {
    fn keep(&mut self, name: &str, value: Value) {
        self.kept.insert(name, value);
    }

    /// A text, or nothing when the member is absent.
    fn text(&mut self, name: &str) -> Option<JsString> {
        match get(self.entry, name) {
            Value::Undefined => None,
            Value::String(ref text) => Some(text.clone()),
            ref other => {
                self.keep(name, other.clone());
                None
            }
        }
    }

    fn string(&mut self, name: &str) -> Option<String> {
        let text = self.text(name)?;
        if String::from_utf16(text.units()).is_err() {
            self.keep(name, Value::String(text.clone()));
        }
        Some(text.to_string_lossy())
    }

    fn number(&mut self, name: &str) -> Option<f64> {
        match get(self.entry, name) {
            Value::Undefined => None,
            Value::Number(n) => Some(n),
            ref other => {
                let read = numeric(other);
                self.keep(name, other.clone());
                Some(read)
            }
        }
    }

    fn flag(&mut self, name: &str) -> bool {
        match get(self.entry, name) {
            Value::Undefined => false,
            Value::Bool(b) => b,
            ref other => {
                let read = truthy(other);
                self.keep(name, other.clone());
                read
            }
        }
    }
}

/// The entry as a caller gets it.
pub(super) fn typed(entry: &Object) -> MemoryEntry {
    let mut r = Reading {
        entry,
        kept: Object::new(),
    };
    let kind = r.text("type").map(|t| t.to_string_lossy());
    let content = r.text("content").unwrap_or_default();
    let tags = get(entry, "tags");
    let tags = match tags
        .as_array()
        .and_then(|a| a.iter().map(|t| t.as_str().cloned()).collect())
    {
        Some(tags) => tags,
        None => {
            r.keep("tags", tags);
            Vec::new()
        }
    };
    let importance = r.string("importance").unwrap_or_default();
    let body = match kind.as_deref() {
        Some("conversation") => MemoryEntryBody::Conversation(ConversationFields {
            user_message: r.text("userMessage").unwrap_or_default(),
            assistant_message: r.text("assistantMessage"),
            turn_number: r.number("turnNumber"),
        }),
        Some("analysis") => MemoryEntryBody::Analysis(AnalysisFields {
            project_path: r.string("projectPath").unwrap_or_default(),
            category: AnalysisCategory::from(r.string("category").unwrap_or_default().as_str()),
            version: r.string("version"),
            analysis_version: None,
        }),
        Some(kind @ ("note" | "insight")) => MemoryEntryBody::Note(NoteFields {
            kind: NoteKind::from(kind),
            title: None,
            source: r.text("source").unwrap_or_default(),
        }),
        Some("error") => MemoryEntryBody::Error(ErrorFields {
            error_category: r.text("errorCategory").unwrap_or_default(),
            error_code: None,
            location: None,
            resolved: r.flag("resolved"),
            resolution: None,
        }),
        Some("command") => MemoryEntryBody::Command(CommandFields {
            command: r.text("command").unwrap_or_default(),
            working_directory: r.string("workingDirectory").unwrap_or_default(),
            exit_code: r.number("exitCode").unwrap_or(0.0),
            success: r.flag("success"),
        }),
        Some("task") => MemoryEntryBody::Task(TaskFields {
            task: r.text("task").unwrap_or_default(),
            status: MemoryTaskStatus::from(r.string("status").unwrap_or_default().as_str()),
            parent_task_id: None,
            due_date: None,
        }),
        Some("project") => MemoryEntryBody::Project(ProjectFields { source: None }),
        other => MemoryEntryBody::Other(other.map(str::to_owned)),
    };
    let base = MemoryEntryBase {
        id: id_of(entry),
        content,
        created_at: r.number("createdAt").unwrap_or(f64::NAN),
        last_accessed_at: r.number("lastAccessedAt"),
        access_count: r.number("accessCount").unwrap_or(0.0),
        tags,
        importance: MemoryImportance::from(importance.as_str()),
        archived: r.flag("archived"),
        embedding: None,
        metadata: match entry.get("metadata") {
            Some(Value::Object(metadata)) => metadata.clone(),
            _ => Object::new(),
        },
        chat_id: r.string("chatId"),
        user_id: r.string("userId"),
        project_id: r.string("projectId"),
        shared: (get(entry, "shared") == Value::Bool(true)).then_some(true),
        unified: None,
        read_from: r.kept,
    };
    MemoryEntry { base, body }
}
