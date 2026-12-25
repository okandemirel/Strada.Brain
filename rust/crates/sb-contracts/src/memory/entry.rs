//! The entry types of `memory/memory.interface.ts`.
//!
//! An entry is a [`MemoryEntryBase`] and the fields of its kind. `MemoryEntry` holds any kind;
//! the named entry types hold one, and `widen` makes a `MemoryEntry` of them.

use sb_js::JsString;
use sb_js::json::Object;

use crate::memory::unified::unified_memory_interface::UnifiedState;
use crate::open_union::open_union;

open_union!(MemoryEntryType {
    Conversation = "conversation",
    Analysis = "analysis",
    Note = "note",
    Command = "command",
    Error = "error",
    Insight = "insight",
    Task = "task",
    /// Project knowledge, distinct from personal recall.
    Project = "project",
});

open_union!(MemoryImportance {
    Low = "low",
    Medium = "medium",
    High = "high",
    Critical = "critical",
});

/// Custom key-value pairs.
pub type MemoryMetadata = Object;

/// The members every entry has.
#[derive(Clone, Debug, PartialEq)]
pub struct MemoryEntryBase {
    pub id: String,
    pub content: JsString,
    pub created_at: f64,
    pub last_accessed_at: Option<f64>,
    pub access_count: f64,
    pub tags: Vec<JsString>,
    pub importance: MemoryImportance,
    pub archived: bool,
    pub embedding: Option<Vec<f64>>,
    pub metadata: MemoryMetadata,
    /// The chat that owns the entry; absent or "default" is unknown ownership. A conversation
    /// entry always has one.
    pub chat_id: Option<String>,
    /// Absent is shared memory. Also read from `metadata.userId` and `metadata.projectId`.
    pub user_id: Option<String>,
    pub project_id: Option<String>,
    /// Explicitly shared with every chat.
    pub shared: Option<bool>,
    /// What a unified store adds to the entry it gives out.
    pub unified: Option<Box<UnifiedState>>,
    /// The object a stored entry was read from: its member order and the members no field
    /// names. Empty for a new entry.
    pub read_from: Object,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry<B> {
    pub base: MemoryEntryBase,
    pub body: B,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConversationFields {
    pub user_message: JsString,
    pub assistant_message: Option<JsString>,
    pub turn_number: Option<f64>,
}

open_union!(AnalysisCategory {
    Structure = "structure",
    Quality = "quality",
    Dependencies = "dependencies",
    Performance = "performance",
});

#[derive(Clone, Debug, PartialEq)]
pub struct AnalysisFields {
    pub project_path: String,
    pub category: AnalysisCategory,
    /// The `version` of an analysis entry.
    pub version: Option<String>,
    /// The `analysisVersion` of a unified one.
    pub analysis_version: Option<String>,
}

open_union!(NoteKind {
    Note = "note",
    Insight = "insight",
});

#[derive(Clone, Debug, PartialEq)]
pub struct NoteFields {
    /// The entry's `type`.
    pub kind: NoteKind,
    pub title: Option<JsString>,
    pub source: JsString,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ErrorFields {
    pub error_category: JsString,
    pub error_code: Option<String>,
    pub location: Option<JsString>,
    pub resolved: bool,
    pub resolution: Option<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CommandFields {
    pub command: JsString,
    pub working_directory: String,
    pub exit_code: f64,
    pub success: bool,
}

open_union!(MemoryTaskStatus {
    Pending = "pending",
    InProgress = "in_progress",
    Completed = "completed",
    Failed = "failed",
    Cancelled = "cancelled",
});

#[derive(Clone, Debug, PartialEq)]
pub struct TaskFields {
    pub task: JsString,
    pub status: MemoryTaskStatus,
    pub parent_task_id: Option<String>,
    pub due_date: Option<f64>,
}

/// A project entry's `projectId` is the base's `project_id`, always there.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectFields {
    pub source: Option<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MemoryEntryBody {
    Conversation(ConversationFields),
    Analysis(AnalysisFields),
    Note(NoteFields),
    Error(ErrorFields),
    Command(CommandFields),
    Task(TaskFields),
    Project(ProjectFields),
    /// A stored row of another `type`, or none; `read_from` holds its members.
    Other(Option<String>),
}

pub type ConversationMemoryEntry = Entry<ConversationFields>;
pub type AnalysisMemoryEntry = Entry<AnalysisFields>;
pub type NoteMemoryEntry = Entry<NoteFields>;
pub type ErrorMemoryEntry = Entry<ErrorFields>;
pub type CommandMemoryEntry = Entry<CommandFields>;
pub type TaskMemoryEntry = Entry<TaskFields>;
pub type ProjectMemoryEntry = Entry<ProjectFields>;
pub type MemoryEntry = Entry<MemoryEntryBody>;

macro_rules! bodies {
    ($($fields:ident => $variant:ident),+) => {$(
        impl From<$fields> for MemoryEntryBody {
            fn from(fields: $fields) -> Self {
                Self::$variant(fields)
            }
        }
    )+};
}
bodies!(
    ConversationFields => Conversation,
    AnalysisFields => Analysis,
    NoteFields => Note,
    ErrorFields => Error,
    CommandFields => Command,
    TaskFields => Task,
    ProjectFields => Project
);

impl<B: Into<MemoryEntryBody>> Entry<B> {
    pub fn widen(self) -> MemoryEntry {
        MemoryEntry {
            base: self.base,
            body: self.body.into(),
        }
    }
}

impl MemoryEntryBody {
    /// The `type` member.
    pub fn entry_type(&self) -> Option<MemoryEntryType> {
        Some(match self {
            Self::Conversation(_) => MemoryEntryType::Conversation,
            Self::Analysis(_) => MemoryEntryType::Analysis,
            Self::Note(note) => MemoryEntryType::from(note.kind.as_str()),
            Self::Error(_) => MemoryEntryType::Error,
            Self::Command(_) => MemoryEntryType::Command,
            Self::Task(_) => MemoryEntryType::Task,
            Self::Project(_) => MemoryEntryType::Project,
            Self::Other(text) => MemoryEntryType::from(text.as_deref()?),
        })
    }
}

/// The scope of a retrieval: results carrying another identity for a named key are left out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MemoryScope {
    pub user_id: Option<String>,
    pub chat_id: Option<String>,
    pub project_id: Option<String>,
}

/// Ownership and sharing of an entry being stored.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MemoryOwnershipOptions {
    pub chat_id: Option<String>,
    /// The person the entry belongs to; their recall finds it from any chat.
    pub user_id: Option<String>,
    pub project_id: Option<String>,
    pub shared: Option<bool>,
}

/// An entry to store: all of one but its `id`, `createdAt` and `accessCount`.
#[derive(Clone, Debug, PartialEq)]
pub struct NewMemoryEntry {
    pub content: JsString,
    pub last_accessed_at: Option<f64>,
    pub tags: Vec<JsString>,
    pub importance: MemoryImportance,
    pub archived: bool,
    pub embedding: Option<Vec<f64>>,
    pub metadata: MemoryMetadata,
    pub chat_id: Option<String>,
    pub user_id: Option<String>,
    pub project_id: Option<String>,
    pub shared: Option<bool>,
    pub body: MemoryEntryBody,
    pub read_from: Object,
}
