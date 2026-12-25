//! Record inputs and readings of the project history, for the ported test files.

use sb_js::json::{self, Value};
use sb_records::history::project_history::{
    ProjectHistoryEvent, ProjectHistoryOwner, ProjectHistoryStore, ReadProjectHistoryQuery,
};

pub fn input(text: &str) -> Value {
    json::parse(text).unwrap()
}

pub fn ask(viewer: Option<&str>, limit: Option<f64>) -> ReadProjectHistoryQuery {
    ReadProjectHistoryQuery {
        viewer: viewer.map(str::to_owned),
        limit: limit.map_or(Value::Undefined, Value::from),
        ..Default::default()
    }
}

pub fn list(store: &ProjectHistoryStore, viewer: Option<&str>) -> Vec<ProjectHistoryEvent> {
    store.list(&ask(viewer, None)).unwrap()
}

/// An owner of this scope and user, with nothing else set.
pub fn owner(scope: &str, user_id: Option<&str>) -> ProjectHistoryOwner {
    ProjectHistoryOwner {
        scope: scope.into(),
        user_id: user_id.map(Into::into),
        ..Default::default()
    }
}

pub fn ids(events: &[ProjectHistoryEvent]) -> Vec<String> {
    events.iter().map(|e| e.id.clone()).collect()
}

pub fn summaries(events: &[ProjectHistoryEvent]) -> Vec<String> {
    events.iter().map(|e| e.summary.to_string_lossy()).collect()
}
