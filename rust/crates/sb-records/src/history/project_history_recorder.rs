//! `history/project-history-recorder.ts`: the seam between a producer and the durable history.
//! A recorder never takes the producer down, and an owner is proven, never widened: 'shared'
//! happens only when the producer says so.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::{Object, Value};
use sb_js::{JsError, JsString};
use sb_log::{Meta, get_logger_safe};

use super::project_history::{
    ProjectHistoryEvent, ProjectHistoryVersion, get_project_history_store,
    is_already_recorded_error, project_history_event_id_for,
};
use crate::daemon::daemon_storage::DaemonStorage;

/// Ownership as a producer knows it. Neither an identity nor `shared` gives 'unknown'.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectHistoryRecorderOwner {
    pub user_id: Option<JsString>,
    pub profile_id: Option<JsString>,
    /// Explicitly project-wide. Never inferred from a missing identity.
    pub shared: bool,
    pub shared_with: Option<Vec<JsString>>,
}

#[derive(Clone, Debug, Default)]
pub struct ProjectHistoryRecorderInput {
    pub kind: String,
    pub summary: JsString,
    pub owner: Option<ProjectHistoryRecorderOwner>,
    pub version: Option<ProjectHistoryVersion>,
    pub payload: Option<Object>,
    /// Defaults to the project the recorder was built for.
    pub project_id: Option<JsString>,
    /// What this fact is, for a producer that is called again on it: it becomes the event
    /// id, so the table refuses the second write, after a restart too.
    pub dedupe_key: Option<JsString>,
}

/// What a producer is given: the recorded event, or `None` when nothing was recorded. An
/// `Err` is what a recorder threw.
pub type ProjectHistoryRecorder =
    Rc<dyn Fn(&ProjectHistoryRecorderInput) -> Result<Option<ProjectHistoryEvent>, AppError>>;

fn logged(result: Result<(), JsError>) -> Result<(), AppError> {
    result.map_err(|e| AppError::new(e.message))
}

/// A recorder over one storage, for one project.
pub fn create_project_history_recorder(
    storage: Rc<DaemonStorage>,
    project_id: &str,
) -> ProjectHistoryRecorder {
    let fallback_project = JsString::from(sb_js::trim(project_id));
    Rc::new(move |input| {
        let project_id = input
            .project_id
            .as_ref()
            .map(|id| JsString::from_units(sb_js::trim_units(id.units()).to_vec()))
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| fallback_project.clone());
        let mut event = Object::new();
        event.insert("kind", input.kind.as_str());
        event.insert("projectId", project_id);
        event.insert("summary", input.summary.clone());
        event.insert("owner", to_owner(input.owner.as_ref()));
        if let Some(version) = &input.version {
            let mut object = Object::new();
            if let Some(revision) = &version.campaign_revision {
                object.insert("campaignRevision", revision.clone());
            }
            if let Some(sha) = &version.commit_sha {
                object.insert("commitSha", sha.clone());
            }
            event.insert("version", object);
        }
        if let Some(payload) = &input.payload {
            event.insert("payload", payload.clone());
        }
        let dedupe_key = input.dedupe_key.as_ref().filter(|key| !key.is_empty());
        if let Some(key) = dedupe_key {
            event.insert("id", project_history_event_id_for(&input.kind, key));
        }
        match get_project_history_store(&storage).record(&Value::Object(event)) {
            Ok(recorded) => Ok(Some(recorded)),
            // A fact already on the record is the dedupe working.
            Err(error) if is_already_recorded_error(&error) => {
                let mut meta = Meta::new();
                meta.insert("kind", input.kind.as_str());
                meta.insert(
                    "dedupeKey",
                    input
                        .dedupe_key
                        .clone()
                        .map_or(Value::Undefined, Value::String),
                );
                logged(
                    get_logger_safe().debug("Project history event already recorded", Some(meta)),
                )?;
                Ok(None)
            }
            // Losing a row is a reporting defect; failing the work for it would be worse.
            Err(error) => {
                let mut meta = Meta::new();
                meta.insert("kind", input.kind.as_str());
                meta.insert("error", error.to_string());
                logged(
                    get_logger_safe().warn("Project history event was not recorded", Some(meta)),
                )?;
                Ok(None)
            }
        }
    })
}

/// Producer facts to a stored scope: `shared` is the only route to 'shared'.
fn to_owner(owner: Option<&ProjectHistoryRecorderOwner>) -> Value {
    let mut out = Object::new();
    let shared = owner.is_some_and(|o| o.shared);
    out.insert("scope", if shared { "shared" } else { "user" });
    let Some(owner) = owner else {
        return Value::Object(out);
    };
    if !shared {
        for (key, id) in [("userId", &owner.user_id), ("profileId", &owner.profile_id)] {
            if let Some(id) = id.as_ref().filter(|id| !id.is_empty()) {
                out.insert(key, id.clone());
            }
        }
    }
    if let Some(ids) = owner.shared_with.as_ref().filter(|ids| !ids.is_empty()) {
        let ids = ids.iter().map(|id| Value::String(id.clone())).collect();
        out.insert("sharedWith", Value::Array(ids));
    }
    Value::Object(out)
}

/// Calls a recorder that may be anybody's, and does not let it interrupt the caller.
pub fn safe_record_project_history(
    recorder: Option<&ProjectHistoryRecorder>,
    input: &ProjectHistoryRecorderInput,
) -> Result<Option<ProjectHistoryEvent>, AppError> {
    let Some(recorder) = recorder else {
        return Ok(None);
    };
    match recorder(input) {
        Ok(event) => Ok(event),
        Err(error) => {
            let mut meta = Meta::new();
            meta.insert("kind", input.kind.as_str());
            meta.insert("error", error.message);
            logged(get_logger_safe().warn(
                "Project history recorder threw; the work is unaffected",
                Some(meta),
            ))?;
            Ok(None)
        }
    }
}
