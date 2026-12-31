//! `agent-core/observers/file-watch-observer.ts`: file events buffered between collects.
//! W9-03, owner list: written and never wired.

use std::cell::RefCell;

use sb_contracts::AppError;
use sb_js::json::{Object, Value};

use crate::agent_core::observation_types::{
    AgentObservation, ObservationOptions, ObservationSource, Observer, create_observation,
};

const MAX_BUFFER: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileEventType {
    Add,
    Change,
    Unlink,
}

impl FileEventType {
    fn as_str(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Change => "change",
            Self::Unlink => "unlink",
        }
    }
}

#[derive(Clone, Debug)]
pub struct FileEvent {
    pub r#type: FileEventType,
    pub path: String,
    pub timestamp: f64,
}

#[derive(Default)]
pub struct FileWatchObserver {
    buffer: RefCell<Vec<FileEvent>>,
}

impl FileWatchObserver {
    pub fn new() -> Self {
        Self::default()
    }

    /// Called by the file watcher's integration.
    pub fn push_event(&self, event: FileEvent) {
        let mut buffer = self.buffer.borrow_mut();
        if buffer.len() < MAX_BUFFER {
            buffer.push(event);
        }
    }
}

impl Observer for FileWatchObserver {
    fn name(&self) -> &str {
        "file-watch-observer"
    }

    fn collect(&self) -> Result<Vec<AgentObservation>, AppError> {
        let events = self.buffer.take();
        if events.is_empty() {
            return Ok(Vec::new());
        }
        let count = |kind| events.iter().filter(|e| e.r#type == kind).count();
        let added = count(FileEventType::Add);
        let changed = count(FileEventType::Change);
        let unlinked = count(FileEventType::Unlink);

        let parts: Vec<String> = [
            (changed, "modified"),
            (added, "added"),
            (unlinked, "deleted"),
        ]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| format!("{n} {what}"))
        .collect();

        let priority = if unlinked > 0 {
            70.0
        } else if changed > 0 {
            50.0
        } else {
            30.0
        };

        let mut by_type = Object::new();
        for (name, n) in [("add", added), ("change", changed), ("unlink", unlinked)] {
            by_type.insert(name, Value::from(n as f64));
        }
        let files = events
            .iter()
            .take(10)
            .map(|e| Value::from(format!("{}: {}", e.r#type.as_str(), e.path)))
            .collect();
        let mut context = Object::new();
        context.insert("eventCount", Value::from(events.len() as f64));
        context.insert("files", Value::Array(files));
        context.insert("byType", Value::Object(by_type));

        Ok(vec![create_observation(
            ObservationSource::FileWatch,
            format!("File changes: {}", parts.join(", ")),
            ObservationOptions {
                priority: Some(priority),
                context: Some(context),
                actionable: None,
            },
        )])
    }
}
