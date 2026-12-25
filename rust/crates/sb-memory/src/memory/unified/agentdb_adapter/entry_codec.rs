//! `normalizeEntry` and the readers it uses.
//!
//! The original spreads the stored object and fills in what its kind wants: a member the object
//! has wins over the metadata key. An object has those members when this session's store made it
//! (the body variant of its kind) and none when it was loaded ([`MemoryEntryBody::Other`]).

use sb_contracts::AppError;
use sb_contracts::memory::memory_interface::{
    AnalysisCategory, AnalysisFields, CommandFields, ConversationFields, ConversationMemoryEntry,
    Entry, ErrorFields, MemoryEntry, MemoryEntryBody, MemoryImportance, MemoryTaskStatus,
    NoteFields, NoteKind, ProjectFields, TaskFields,
};
use sb_contracts::memory::unified::unified_memory_interface::UnifiedMemoryEntry;
use sb_js::JsString;
use sb_js::json::{Object, Value};

pub fn is_memory_importance(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        ["low", "medium", "high", "critical"]
            .iter()
            .any(|level| s == &JsString::from(*level))
    })
}

/// `None`: `undefined`, for a level that is none.
pub fn importance_to_score(importance: &MemoryImportance) -> Option<f64> {
    match importance {
        MemoryImportance::Low => Some(0.25),
        MemoryImportance::Medium => Some(0.5),
        MemoryImportance::High => Some(0.8),
        MemoryImportance::Critical => Some(0.95),
        MemoryImportance::Other(_) => None,
    }
}

/// The error of a member read on the `undefined` that an unknown type normalises to.
pub(super) fn undefined_entry(member: &str) -> AppError {
    AppError {
        name: "TypeError".to_owned(),
        ..AppError::new(format!(
            "Cannot read properties of undefined (reading '{member}')"
        ))
    }
}

/// `entry.type`.
pub(super) fn type_of(entry: &MemoryEntry) -> Option<String> {
    match entry.base.read_from.get("type") {
        Some(Value::String(s)) => Some(s.to_string_lossy()),
        Some(_) => None,
        None => entry.body.entry_type().map(|t| t.as_str().to_owned()),
    }
}

/// `entry.type === "conversation" && entry.chatId === chatId`.
pub(super) fn is_conversation_of(
    entry: MemoryEntry,
    chat_id: &str,
) -> Option<ConversationMemoryEntry> {
    let owned = entry.base.read_from.get("chatId").is_none()
        && entry.base.chat_id.as_deref() == Some(chat_id);
    match entry.body {
        MemoryEntryBody::Conversation(body) if owned => Some(Entry {
            base: entry.base,
            body,
        }),
        _ => None,
    }
}

struct Reader {
    metadata: Object,
    read_from: Object,
}

impl Reader {
    fn metadata_text(&self, key: &str) -> Option<JsString> {
        self.metadata.get(key).and_then(Value::as_str).cloned()
    }

    fn metadata_number(&self, key: &str) -> Option<f64> {
        self.metadata
            .get(key)
            .and_then(Value::as_number)
            .filter(|n| n.is_finite())
    }

    fn metadata_bool(&self, key: &str) -> Option<bool> {
        self.metadata.get(key).and_then(Value::as_bool)
    }

    /// A text in a `String` field; one it cannot hold is also kept as it is.
    fn narrow(&mut self, name: &str, text: JsString) -> String {
        if String::from_utf16(text.units()).is_err() {
            self.read_from.insert(name, Value::String(text.clone()));
        }
        text.to_string_lossy()
    }
}

/// `normalizeEntry`. `None` is the `undefined` an entry of no known type gives.
pub(super) fn normalize_entry(raw: &UnifiedMemoryEntry) -> Option<MemoryEntry> {
    let mut entry = raw.clone().into_memory_entry();
    let kind = type_of(&entry)?;
    let domain = raw.state.domain.clone();
    let content = entry.base.content.clone();
    let kept_content = entry.base.read_from.get("content").cloned();
    let mut reader = Reader {
        metadata: entry.base.metadata.clone(),
        read_from: std::mem::take(&mut entry.base.read_from),
    };
    let body = std::mem::replace(&mut entry.body, MemoryEntryBody::Other(None));
    // `?? rawEntry.content`, where the stored content is no text.
    let fall_back = |reader: &mut Reader, name: &str| {
        if let Some(value) = &kept_content {
            reader.read_from.insert(name, value.clone());
        }
        content.clone()
    };

    let body = match kind.as_str() {
        "conversation" => {
            let raw = match body {
                MemoryEntryBody::Conversation(fields) => Some(fields),
                _ => None,
            };
            let chat_id = match reader.read_from.get("chatId") {
                Some(Value::String(s)) => Some(s.to_string_lossy()),
                Some(_) => None,
                None => entry.base.chat_id.clone(),
            }
            .filter(|id| !id.is_empty());
            if chat_id.is_none()
                || !matches!(reader.read_from.get("chatId"), Some(Value::String(_)))
            {
                reader.read_from.remove("chatId");
            }
            entry.base.chat_id = Some(chat_id.unwrap_or_else(|| "default".to_owned()));
            let (user_message, assistant_message, turn_number) = match raw {
                Some(f) => (Some(f.user_message), f.assistant_message, f.turn_number),
                None => (None, None, None),
            };
            let user_message = match user_message.or_else(|| reader.metadata_text("userMessage")) {
                Some(message) => message,
                None => fall_back(&mut reader, "userMessage"),
            };
            MemoryEntryBody::Conversation(ConversationFields {
                user_message,
                assistant_message: assistant_message
                    .or_else(|| reader.metadata_text("assistantMessage")),
                turn_number: turn_number.or_else(|| reader.metadata_number("turnNumber")),
            })
        }
        "analysis" => {
            let raw_fields = match body {
                MemoryEntryBody::Analysis(fields) => Some(fields),
                _ => None,
            };
            let (project_path, category, version, analysis_version) = match raw_fields {
                Some(f) => (
                    Some(f.project_path),
                    Some(f.category),
                    f.version,
                    f.analysis_version,
                ),
                None => (None, None, None, None),
            };
            let project_path = match project_path {
                Some(path) => path,
                None => match reader.metadata_text("projectPath") {
                    Some(path) => reader.narrow("projectPath", path),
                    None => domain.clone().unwrap_or_else(|| "unknown".to_owned()),
                },
            };
            let category = category
                .or_else(|| {
                    reader
                        .metadata_text("category")
                        .map(|c| AnalysisCategory::from(c.to_string_lossy().as_str()))
                })
                .unwrap_or(AnalysisCategory::Structure);
            // A unified entry's own `version` is its number, which `state` holds.
            let version = match version {
                Some(version) => Some(version),
                None if raw.state.version.is_some()
                    || reader.read_from.get("version").is_some() =>
                {
                    None
                }
                None => Some(match &analysis_version {
                    Some(version) => version.clone(),
                    None => match reader.metadata_text("analysisVersion") {
                        Some(version) => reader.narrow("version", version),
                        None => "1.0".to_owned(),
                    },
                }),
            };
            MemoryEntryBody::Analysis(AnalysisFields {
                project_path,
                category,
                version,
                analysis_version,
            })
        }
        "note" | "insight" => {
            let (title, source) = match body {
                MemoryEntryBody::Note(f) => (f.title, Some(f.source)),
                _ => (None, None),
            };
            MemoryEntryBody::Note(NoteFields {
                kind: NoteKind::from(kind.as_str()),
                title: title.or_else(|| reader.metadata_text("title")),
                source: source
                    .or_else(|| reader.metadata_text("source"))
                    .unwrap_or_else(|| "user".into()),
            })
        }
        "error" => {
            let raw = match body {
                MemoryEntryBody::Error(fields) => Some(fields),
                _ => None,
            };
            let code = match &raw {
                Some(f) if f.error_code.is_some() => f.error_code.clone(),
                _ => reader
                    .metadata_text("errorCode")
                    .map(|code| reader.narrow("errorCode", code)),
            };
            MemoryEntryBody::Error(ErrorFields {
                error_category: raw
                    .as_ref()
                    .map(|f| f.error_category.clone())
                    .or_else(|| reader.metadata_text("errorCategory"))
                    .unwrap_or_else(|| "general".into()),
                error_code: code,
                location: raw
                    .as_ref()
                    .and_then(|f| f.location.clone())
                    .or_else(|| reader.metadata_text("location")),
                resolved: raw
                    .as_ref()
                    .map(|f| f.resolved)
                    .or_else(|| reader.metadata_bool("resolved"))
                    .unwrap_or(false),
                resolution: raw
                    .and_then(|f| f.resolution)
                    .or_else(|| reader.metadata_text("resolution")),
            })
        }
        "command" => {
            let raw = match body {
                MemoryEntryBody::Command(fields) => Some(fields),
                _ => None,
            };
            let command = match raw
                .as_ref()
                .map(|f| f.command.clone())
                .or_else(|| reader.metadata_text("command"))
            {
                Some(command) => command,
                None => fall_back(&mut reader, "command"),
            };
            let working_directory = match &raw {
                Some(f) => f.working_directory.clone(),
                None => match reader.metadata_text("workingDirectory") {
                    Some(dir) => reader.narrow("workingDirectory", dir),
                    None => ".".to_owned(),
                },
            };
            MemoryEntryBody::Command(CommandFields {
                command,
                working_directory,
                exit_code: raw
                    .as_ref()
                    .map(|f| f.exit_code)
                    .or_else(|| reader.metadata_number("exitCode"))
                    .unwrap_or(0.0),
                success: raw
                    .map(|f| f.success)
                    .or_else(|| reader.metadata_bool("success"))
                    .unwrap_or(true),
            })
        }
        "task" => {
            let raw = match body {
                MemoryEntryBody::Task(fields) => Some(fields),
                _ => None,
            };
            let task = match raw
                .as_ref()
                .map(|f| f.task.clone())
                .or_else(|| reader.metadata_text("task"))
            {
                Some(task) => task,
                None => fall_back(&mut reader, "task"),
            };
            let status = raw.as_ref().map(|f| f.status.clone()).or_else(|| {
                reader
                    .metadata_text("status")
                    .map(|s| MemoryTaskStatus::from(s.to_string_lossy().as_str()))
            });
            let parent_task_id = match raw.as_ref().and_then(|f| f.parent_task_id.clone()) {
                Some(id) => Some(id),
                None => reader
                    .metadata_text("parentTaskId")
                    .filter(|id| !id.is_empty())
                    .map(|id| reader.narrow("parentTaskId", id)),
            };
            MemoryEntryBody::Task(TaskFields {
                task,
                status: status.unwrap_or(MemoryTaskStatus::Pending),
                parent_task_id,
                due_date: raw
                    .and_then(|f| f.due_date)
                    .or_else(|| reader.metadata_number("dueDate")),
            })
        }
        "project" => {
            let source = match body {
                MemoryEntryBody::Project(fields) => fields.source,
                _ => None,
            };
            // `rawEntry.projectId ?? metadata ?? domain`: a stored `null` falls back too.
            if matches!(reader.read_from.get("projectId"), Some(Value::Null)) {
                reader.read_from.remove("projectId");
                entry.base.project_id = None;
            }
            if entry.base.project_id.is_none() && reader.read_from.get("projectId").is_none() {
                entry.base.project_id = Some(match reader.metadata_text("projectId") {
                    Some(id) => reader.narrow("projectId", id),
                    None => domain.clone().unwrap_or_else(|| "unknown".to_owned()),
                });
            }
            MemoryEntryBody::Project(ProjectFields {
                source: source.or_else(|| reader.metadata_text("source")),
            })
        }
        _ => return None,
    };

    entry.base.read_from = reader.read_from;
    entry.body = body;
    Some(entry)
}
