//! `history/project-history.ts`: the append-only project history (decisions, deliveries,
//! milestones) in the daemon's database, scoped by owner and bound to a version. A row that
//! cannot be attributed reaches nobody, and `recordedAt` never goes backwards.
//!
//! What a writer hands over is the object itself, so that what is wrong with it is refused with
//! the original's words.

use std::cell::Cell;
use std::rc::Rc;

use sb_js::json::{self, Object, Value};
use sb_js::number::parse_int;
use sb_js::{DepthGuard, JsError, JsString, len16};
use sha2::{Digest, Sha256};

use crate::daemon::daemon_storage::{
    DaemonStorage, DaemonStorageError, ProjectHistoryQuery, ProjectHistoryRow,
};
use crate::host::{date_now, hex, random_hex4};

/// The things a person later asks about.
pub const PROJECT_HISTORY_KINDS: [&str; 3] = ["decision", "delivery", "milestone"];

pub const PROJECT_HISTORY_DEFAULT_LIMIT: f64 = 50.0;
pub const PROJECT_HISTORY_MAX_LIMIT: f64 = 500.0;
/// An identity longer than this, or one holding a comma, is not an identity.
pub const PROJECT_HISTORY_MAX_IDENTITY_LENGTH: usize = 200;
const MAX_SUMMARY_LENGTH: usize = 2000;
const MAX_PAYLOAD_BYTES: usize = 64 * 1024;
const MAX_SHARED_WITH: usize = 64;
/// Ten base-36 digits keep every clock inside the reader's `[0-9a-z]{6,12}`.
const EVENT_ID_TIMESTAMP_WIDTH: usize = 10;
/// How deep `String(array)` goes before the stack is out.
const JOIN_DEPTH: usize = 4_400;

#[derive(Debug, thiserror::Error)]
pub enum ProjectHistoryError {
    /// An `Error` thrown here.
    #[error("{0}")]
    Refused(String),
    #[error(transparent)]
    Storage(#[from] DaemonStorageError),
    #[error("{}", .0.message)]
    Js(#[from] JsError),
}

impl ProjectHistoryError {
    /// `error.name`.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Refused(_) => "Error",
            Self::Storage(e) => e.name(),
            Self::Js(e) => match e.kind {
                sb_js::ErrorKind::SyntaxError => "SyntaxError",
                sb_js::ErrorKind::TypeError => "TypeError",
                sb_js::ErrorKind::RangeError => "RangeError",
            },
        }
    }
}

fn refused(message: impl Into<String>) -> ProjectHistoryError {
    ProjectHistoryError::Refused(message.into())
}

/// Who may read an event: the named identity and `shared_with` ('user'), every caller
/// ('shared') or nobody ('unknown').
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectHistoryOwner {
    pub scope: JsString,
    pub user_id: Option<JsString>,
    /// The web portal's profile id.
    pub profile_id: Option<JsString>,
    pub shared_with: Option<Vec<JsString>>,
}

/// The build an event refers to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectHistoryVersion {
    pub campaign_revision: Option<JsString>,
    pub commit_sha: Option<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProjectHistoryEvent {
    pub id: String,
    pub kind: JsString,
    pub project_id: JsString,
    pub owner: ProjectHistoryOwner,
    pub version: ProjectHistoryVersion,
    pub summary: JsString,
    pub payload: Object,
    /// Monotonic, milliseconds.
    pub recorded_at: f64,
}

fn object<const N: usize>(entries: [(&str, Option<Value>); N]) -> Value {
    Value::Object(
        entries
            .into_iter()
            .filter_map(|(key, value)| Some((key, value?)))
            .collect(),
    )
}

fn string(value: &Option<JsString>) -> Option<Value> {
    value.clone().map(Value::String)
}

impl ProjectHistoryOwner {
    /// The object as the original builds it.
    pub fn to_value(&self) -> Value {
        let shared = self
            .shared_with
            .as_ref()
            .map(|ids| Value::Array(ids.iter().map(|id| Value::String(id.clone())).collect()));
        object([
            ("scope", Some(Value::String(self.scope.clone()))),
            ("userId", string(&self.user_id)),
            ("profileId", string(&self.profile_id)),
            ("sharedWith", shared),
        ])
    }
}

impl ProjectHistoryEvent {
    /// The object as the original builds it.
    pub fn to_value(&self) -> Value {
        let version = object([
            ("campaignRevision", string(&self.version.campaign_revision)),
            ("commitSha", string(&self.version.commit_sha)),
        ]);
        object([
            ("id", Some(self.id.as_str().into())),
            ("kind", Some(Value::String(self.kind.clone()))),
            ("projectId", Some(Value::String(self.project_id.clone()))),
            ("owner", Some(self.owner.to_value())),
            ("version", Some(version)),
            ("summary", Some(Value::String(self.summary.clone()))),
            ("payload", Some(Value::Object(self.payload.clone()))),
            ("recordedAt", Some(self.recorded_at.into())),
        ])
    }
}

/// `String(value)`.
fn js_string_of(value: &Value) -> Result<String, JsError> {
    match value {
        Value::Object(_) => Ok("[object Object]".to_owned()),
        other => sb_js::template_string(other, &mut DepthGuard::new(JOIN_DEPTH)),
    }
}

/// `value?.[key]`: `undefined` when there is none.
fn member<'a>(value: &'a Value, key: &str) -> &'a Value {
    static UNDEFINED: Value = Value::Undefined;
    value.get(key).unwrap_or(&UNDEFINED)
}

fn trimmed(value: &JsString) -> JsString {
    JsString::from_units(sb_js::trim_units(value.units()).to_vec())
}

fn is_hex(text: &str, length: usize) -> bool {
    len16(text) == length && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// True for a well-formed event id: `hist_<kind>_<6 to 12 base-36>_<8 hex>`.
pub fn is_project_history_event_id(value: &str) -> bool {
    let mut parts = value.split('_');
    let (Some("hist"), Some(kind), Some(stamp), Some(random), None) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return false;
    };
    PROJECT_HISTORY_KINDS.contains(&kind)
        && (6..=12).contains(&len16(stamp))
        && stamp
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'z'))
        && is_hex(random, 8)
}

/// `value.toString(36)` of a whole number that is not negative, as V8 writes it: the digits a
/// double no longer holds are zeros.
fn base36(value: f64) -> String {
    const TWO_TO_53: f64 = 9_007_199_254_740_992.0;
    let mut rest = value;
    let mut digits = Vec::new();
    while rest / 36.0 >= TWO_TO_53 {
        rest /= 36.0;
        digits.push('0');
    }
    loop {
        let remainder = rest % 36.0;
        digits.extend(std::char::from_digit(remainder as u32, 36));
        rest = (rest - remainder) / 36.0;
        if rest <= 0.0 {
            break;
        }
    }
    digits.iter().rev().collect()
}

/// Mints an id for a new event of `kind`; `now` defaults to the clock.
pub fn new_project_history_event_id(
    kind: &str,
    now: Option<f64>,
) -> Result<String, ProjectHistoryError> {
    let now = now.unwrap_or_else(date_now);
    let millis = if now.is_finite() {
        now.floor().max(0.0)
    } else {
        0.0
    };
    let stamp = base36(millis);
    let id = format!(
        "hist_{kind}_{stamp:0>width$}_{}",
        random_hex4(),
        width = EVENT_ID_TIMESTAMP_WIDTH
    );
    if !is_project_history_event_id(&id) {
        return Err(refused(format!(
            "Refusing to mint a project history event id its own reader rejects: {id}"
        )));
    }
    Ok(id)
}

/// The id a fact always gets, so that the append-only table refuses the second write of it.
pub fn project_history_event_id_for(kind: &str, key: &JsString) -> String {
    let text = format!("{kind}:{}", key.to_string_lossy());
    let digest = hex(&Sha256::digest(text.as_bytes()));
    format!(
        "hist_{kind}_{}_{}",
        digest.get(..10).unwrap_or_default(),
        digest.get(10..18).unwrap_or_default()
    )
}

/// True when `error` is the append-only table refusing a fact it already holds.
pub fn is_already_recorded_error(error: &ProjectHistoryError) -> bool {
    error.to_string().contains("already recorded")
}

/// True for one of the three kinds.
pub fn is_project_history_kind(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|s| PROJECT_HISTORY_KINDS.iter().any(|kind| *s == *kind))
}

/// An identity as stored: trimmed, or `None` when it is not usable.
fn normalize_identity(value: &Value, field: &str) -> Result<Option<JsString>, ProjectHistoryError> {
    let value = match value {
        Value::Undefined | Value::Null => return Ok(None),
        Value::String(s) => trimmed(s),
        _ => return Err(refused(format!("{field} must be a string"))),
    };
    if value.is_empty() {
        return Ok(None);
    }
    if value.len() > PROJECT_HISTORY_MAX_IDENTITY_LENGTH {
        return Err(refused(format!(
            "{field} is too long (max {PROJECT_HISTORY_MAX_IDENTITY_LENGTH})"
        )));
    }
    if value.units().contains(&u16::from(b',')) {
        return Err(refused(format!("{field} must not contain a comma")));
    }
    Ok(Some(value))
}

/// A commit sha, lowercased. Abbreviated shas are fine.
fn normalize_commit_sha(value: &Value) -> Result<Option<JsString>, ProjectHistoryError> {
    let value = match value {
        Value::Undefined | Value::Null => return Ok(None),
        Value::String(s) => trimmed(s),
        _ => return Err(refused("commitSha must be a string")),
    };
    if value.is_empty() {
        return Ok(None);
    }
    let sha = value
        .to_utf8()
        .filter(|s| (7..=64).contains(&len16(s)) && s.bytes().all(|b| b.is_ascii_hexdigit()));
    match sha {
        Some(sha) => Ok(Some(sha.to_ascii_lowercase().into())),
        None => {
            let shown = json::stringify(&Value::String(value))?;
            Err(refused(format!("commitSha {shown} is not a commit sha")))
        }
    }
}

fn normalize_revision(value: &Value) -> Result<Option<JsString>, ProjectHistoryError> {
    let value = match value {
        Value::Undefined | Value::Null => return Ok(None),
        Value::String(s) => trimmed(s),
        _ => return Err(refused("campaignRevision must be a string")),
    };
    if value.is_empty() {
        return Ok(None);
    }
    if value.len() > 200 {
        return Err(refused("campaignRevision is too long (max 200)"));
    }
    Ok(Some(value))
}

/// Ownership as it will be stored. A 'user' event without an identity is downgraded to
/// 'unknown', whatever its `sharedWith` says.
pub fn normalize_project_history_owner(
    owner: &Value,
) -> Result<ProjectHistoryOwner, ProjectHistoryError> {
    let scope = member(owner, "scope");
    let Some(scope) = scope
        .as_str()
        .filter(|s| **s == "user" || **s == "shared" || **s == "unknown")
    else {
        return Err(refused(format!(
            "owner.scope must be one of user | shared | unknown (got {})",
            js_string_of(scope)?
        )));
    };
    let user_id = normalize_identity(member(owner, "userId"), "owner.userId")?;
    let profile_id = normalize_identity(member(owner, "profileId"), "owner.profileId")?;
    let shared_raw = member(owner, "sharedWith");
    let listed = match shared_raw {
        Value::Undefined => &[][..],
        Value::Array(items) => items.as_slice(),
        _ => return Err(refused("owner.sharedWith must be an array")),
    };
    if listed.len() > MAX_SHARED_WITH {
        return Err(refused(format!(
            "owner.sharedWith holds too many identities (max {MAX_SHARED_WITH})"
        )));
    }
    let mut shared_with: Vec<JsString> = Vec::new();
    for id in listed {
        if let Some(id) = normalize_identity(id, "owner.sharedWith[]")?
            && !shared_with.contains(&id)
        {
            shared_with.push(id);
        }
    }
    if *scope == "user" && user_id.is_none() && profile_id.is_none() {
        // Unattributable: reaches nobody.
        return Ok(ProjectHistoryOwner {
            scope: "unknown".into(),
            ..ProjectHistoryOwner::default()
        });
    }
    Ok(ProjectHistoryOwner {
        scope: scope.clone(),
        user_id,
        profile_id,
        shared_with: (!shared_with.is_empty()).then_some(shared_with),
    })
}

/// What a reader asks for. Without a viewer: 'shared' events only.
#[derive(Clone, Debug, Default)]
pub struct ReadProjectHistoryQuery {
    pub viewer: Option<String>,
    pub project_id: Option<String>,
    pub kinds: Option<Vec<String>>,
    /// See [`clamp_limit`].
    pub limit: Value,
}

/// The append-only history over one storage. The only state is the monotonic watermark.
pub struct ProjectHistoryStore {
    storage: Rc<DaemonStorage>,
    high_water_mark: Rc<Cell<Option<f64>>>,
}

impl ProjectHistoryStore {
    /// A store with a watermark of its own; writers use [`get_project_history_store`].
    pub fn new(storage: Rc<DaemonStorage>) -> Self {
        ProjectHistoryStore {
            storage,
            high_water_mark: Rc::default(),
        }
    }

    /// Appends one event and returns it as stored. `input` holds `kind`, `projectId`,
    /// `summary`, `owner`, and optionally `version`, `payload`, `id` and `recordedAt`.
    pub fn record(&self, input: &Value) -> Result<ProjectHistoryEvent, ProjectHistoryError> {
        let kind = member(input, "kind");
        if !is_project_history_kind(kind) {
            return Err(refused(format!(
                "Unknown project history kind {}",
                js_string_of(kind)?
            )));
        }
        let kind = kind.as_str().cloned().unwrap_or_default();
        let required = |key: &str| member(input, key).as_str().map(trimmed).unwrap_or_default();
        let project_id = required("projectId");
        if project_id.is_empty() {
            return Err(refused("projectId is required"));
        }
        if project_id.len() > 400 {
            return Err(refused("projectId is too long (max 400)"));
        }
        let summary = required("summary");
        if summary.is_empty() {
            return Err(refused("summary is required"));
        }
        if summary.len() > MAX_SUMMARY_LENGTH {
            return Err(refused(format!(
                "summary is too long (max {MAX_SUMMARY_LENGTH})"
            )));
        }

        let owner = normalize_project_history_owner(member(input, "owner"))?;
        let given = member(input, "version");
        let version = ProjectHistoryVersion {
            campaign_revision: normalize_revision(member(given, "campaignRevision"))?,
            commit_sha: normalize_commit_sha(member(given, "commitSha"))?,
        };
        // A delivery is the version: one that names none is refused.
        if kind == "delivery" && version.campaign_revision.is_none() && version.commit_sha.is_none()
        {
            return Err(refused(
                "A delivery must name the version it shipped (campaignRevision and/or commitSha)",
            ));
        }

        let payload = match member(input, "payload") {
            Value::Undefined | Value::Null => Object::new(),
            Value::Object(payload) => payload.clone(),
            _ => return Err(refused("payload must be an object")),
        };
        let payload_json = json::stringify(&Value::Object(payload.clone()))?;
        // `Buffer.byteLength`: the one length here that is measured in bytes.
        #[allow(clippy::disallowed_methods)]
        let payload_bytes = payload_json.len();
        if payload_bytes > MAX_PAYLOAD_BYTES {
            return Err(refused(format!(
                "payload is too large (max {MAX_PAYLOAD_BYTES} bytes)"
            )));
        }

        let given_id = member(input, "id");
        let given_id = match given_id {
            Value::Undefined => None,
            Value::String(s) if s.to_utf8().is_some_and(|s| is_project_history_event_id(&s)) => {
                s.to_utf8()
            }
            other => {
                return Err(refused(format!(
                    "{} is not a project history event id",
                    js_string_of(other)?
                )));
            }
        };
        let recorded_at = self.next_timestamp(member(input, "recordedAt"))?;
        let id = match given_id {
            Some(id) => id,
            None => new_project_history_event_id(&kind.to_string_lossy(), Some(recorded_at))?,
        };

        let lossy = |value: &Option<JsString>| value.as_ref().map(JsString::to_string_lossy);
        let row = ProjectHistoryRow {
            id: id.clone(),
            kind: kind.to_string_lossy(),
            project_id: project_id.to_string_lossy(),
            owner_scope: Some(owner.scope.to_string_lossy()),
            owner_user_id: lossy(&owner.user_id),
            owner_profile_id: lossy(&owner.profile_id),
            shared_with: owner.shared_with.as_ref().map(|ids| {
                ids.iter()
                    .map(JsString::to_string_lossy)
                    .collect::<Vec<_>>()
                    .join(",")
            }),
            campaign_revision: lossy(&version.campaign_revision),
            commit_sha: lossy(&version.commit_sha),
            summary: summary.to_string_lossy(),
            payload: payload_json,
            recorded_at,
        };
        self.storage.insert_project_history_row(&row)?;
        Ok(ProjectHistoryEvent {
            id,
            kind,
            project_id,
            owner,
            version,
            summary,
            payload,
            recorded_at,
        })
    }

    /// The newest events this viewer may see, newest first.
    pub fn list(
        &self,
        query: &ReadProjectHistoryQuery,
    ) -> Result<Vec<ProjectHistoryEvent>, ProjectHistoryError> {
        let limit = clamp_limit(&query.limit)?;
        let rows = self
            .storage
            .list_project_history_rows(&ProjectHistoryQuery {
                viewer: query.viewer.clone().filter(|v| !v.is_empty()),
                project_id: query.project_id.clone(),
                kinds: query.kinds.clone(),
                limit: Some(limit),
            })?;
        Ok(rows.iter().map(row_to_event).collect())
    }

    /// One event, if this viewer may see it.
    pub fn get(
        &self,
        id: &str,
        viewer: Option<&str>,
    ) -> Result<Option<ProjectHistoryEvent>, ProjectHistoryError> {
        if !is_project_history_event_id(id) {
            return Ok(None);
        }
        let row = self.storage.get_project_history_row(id, viewer)?;
        Ok(row.as_ref().map(row_to_event))
    }

    /// Never behind anything already recorded: the watermark is loaded from the table on
    /// first use, so it survives a restart with a clock that moved backwards.
    fn next_timestamp(&self, hint: &Value) -> Result<f64, ProjectHistoryError> {
        let high = match self.high_water_mark.get() {
            Some(high) => high,
            None => {
                let high = self.storage.get_project_history_high_water_mark()?;
                self.high_water_mark.set(Some(high));
                high
            }
        };
        let wall = match hint.as_number() {
            Some(hint) if hint.is_finite() => hint.floor(),
            _ => date_now(),
        };
        let next = wall.max(high + 1.0);
        self.high_water_mark.set(Some(next));
        Ok(next)
    }
}

/// A limit that is always a sane positive integer.
pub fn clamp_limit(limit: &Value) -> Result<f64, JsError> {
    let parsed = match limit {
        Value::Number(n) => *n,
        Value::Undefined | Value::Null => f64::NAN,
        other => parse_int(&js_string_of(other)?, 10),
    };
    if !parsed.is_finite() || parsed <= 0.0 {
        return Ok(PROJECT_HISTORY_DEFAULT_LIMIT);
    }
    Ok(parsed.floor().min(PROJECT_HISTORY_MAX_LIMIT))
}

fn row_to_event(row: &ProjectHistoryRow) -> ProjectHistoryEvent {
    let kept = |value: &Option<String>| {
        value
            .as_deref()
            .filter(|v| !v.is_empty())
            .map(JsString::from)
    };
    let shared_with: Vec<JsString> = row
        .shared_with
        .as_deref()
        .unwrap_or_default()
        .split(',')
        .filter(|id| !id.is_empty())
        .map(JsString::from)
        .collect();
    ProjectHistoryEvent {
        id: row.id.clone(),
        kind: row.kind.as_str().into(),
        project_id: row.project_id.as_str().into(),
        owner: ProjectHistoryOwner {
            scope: row.owner_scope.as_deref().unwrap_or("unknown").into(),
            user_id: kept(&row.owner_user_id),
            profile_id: kept(&row.owner_profile_id),
            shared_with: (!shared_with.is_empty()).then_some(shared_with),
        },
        version: ProjectHistoryVersion {
            campaign_revision: kept(&row.campaign_revision),
            commit_sha: kept(&row.commit_sha),
        },
        summary: row.summary.as_str().into(),
        payload: parse_payload(&row.payload),
        recorded_at: row.recorded_at,
    }
}

fn parse_payload(text: &str) -> Object {
    match json::parse(text) {
        Ok(mut parsed) => match &mut parsed {
            Value::Object(object) => std::mem::take(object),
            _ => Object::new(),
        },
        Err(_) => Object::new(),
    }
}

/// The store of one storage: every writer shares its watermark.
pub fn get_project_history_store(storage: &Rc<DaemonStorage>) -> ProjectHistoryStore {
    ProjectHistoryStore {
        storage: Rc::clone(storage),
        high_water_mark: storage.history_watermark(),
    }
}
