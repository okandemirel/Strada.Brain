//! The record of one run's published changes, the paths it is kept under, and what is accepted
//! of a record read back: it lives inside the user's project, so it is untrusted input.

use sb_js::json::{Object, Value};
use sb_js::{JsString, path};
use sb_rt::common::path_containment::{NATIVE, is_strictly_inside};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::fsx;
use crate::re::{fixed, test};

/// `<project>/.strada/lease-changes`, excluded from every lease walk.
pub const CHANGE_REVIEW_DIRNAME: &str = ".strada/lease-changes";
/// Where the project's pre-run bytes are kept.
pub(super) const PREVIOUS_DIR: &str = "previous";

/// What an undo would do to one path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndoAction {
    /// The run overwrote a file the project already had.
    Restore,
    /// The run created a file the project did not have.
    Delete,
    /// The run deleted a file the project had.
    RestoreDeleted,
}

impl UndoAction {
    pub fn as_str(self) -> &'static str {
        match self {
            UndoAction::Restore => "restore",
            UndoAction::Delete => "delete",
            UndoAction::RestoreDeleted => "restore-deleted",
        }
    }

    fn parse(text: &JsString) -> Option<Self> {
        [Self::Restore, Self::Delete, Self::RestoreDeleted]
            .into_iter()
            .find(|a| *text == a.as_str())
    }
}

/// A file stamp, the shape of the lease's `SeedStamp`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FileStamp {
    pub m: f64,
    pub s: f64,
    pub c: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReviewedChange {
    /// Project-relative path, native separators.
    pub path: String,
    pub action: UndoAction,
    /// sha256 of the bytes the run published. Absent for `restore-deleted`.
    pub published_hash: Option<String>,
    /// Stat of the published file, taken right after it landed; never used as proof.
    pub published_stamp: Option<FileStamp>,
    /// Absolute path of the project's pre-run bytes.
    pub previous_path: Option<String>,
    pub previous_hash: Option<String>,
    pub previous_bytes: Option<f64>,
    /// Set when this change cannot be undone at all, with the reason a person can read.
    pub unrecoverable: Option<String>,
    /// The record lists `previousBytes` before `previousHash`, as a commit writes a `restore`;
    /// a `restore-deleted` and a record read back list the hash first.
    pub bytes_before_hash: bool,
}

impl ReviewedChange {
    pub fn new(path: impl Into<String>, action: UndoAction) -> Self {
        ReviewedChange {
            path: path.into(),
            action,
            published_hash: None,
            published_stamp: None,
            previous_path: None,
            previous_hash: None,
            previous_bytes: None,
            unrecoverable: None,
            bytes_before_hash: false,
        }
    }

    pub(super) fn to_value(&self) -> Value {
        let mut o = Object::new();
        o.insert("path", self.path.as_str());
        o.insert("action", self.action.as_str());
        if let Some(hash) = &self.published_hash {
            o.insert("publishedHash", hash.as_str());
        }
        if let Some(stamp) = self.published_stamp {
            let mut s = Object::new();
            s.insert("m", stamp.m);
            s.insert("s", stamp.s);
            s.insert("c", stamp.c);
            o.insert("publishedStamp", s);
        }
        if let Some(previous) = &self.previous_path {
            o.insert("previousPath", previous.as_str());
        }
        let hash = |o: &mut Object| {
            if let Some(hash) = &self.previous_hash {
                o.insert("previousHash", hash.as_str());
            }
        };
        if !self.bytes_before_hash {
            hash(&mut o);
        }
        if let Some(bytes) = self.previous_bytes {
            o.insert("previousBytes", bytes);
        }
        if self.bytes_before_hash {
            hash(&mut o);
        }
        if let Some(why) = &self.unrecoverable {
            o.insert("unrecoverable", why.as_str());
        }
        Value::Object(o)
    }
}

/// The project commits the lease replay made, and the sha it built them on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReviewedHistory {
    pub base: String,
    pub head: String,
    pub commits: Vec<String>,
    /// Paths the replay staged, in git's own form.
    pub paths: Vec<String>,
    /// The object of a record read back, which is rewritten as it stands.
    pub raw: Option<Value>,
}

impl ReviewedHistory {
    pub(super) fn to_value(&self) -> Value {
        if let Some(raw) = &self.raw {
            return raw.clone();
        }
        let mut o = Object::new();
        o.insert("base", self.base.as_str());
        o.insert("head", self.head.as_str());
        o.insert("commits", self.commits.clone());
        o.insert("paths", self.paths.clone());
        Value::Object(o)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeReviewStatus {
    Open,
    Kept,
    Undone,
    PartiallyUndone,
}

impl ChangeReviewStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ChangeReviewStatus::Open => "open",
            ChangeReviewStatus::Kept => "kept",
            ChangeReviewStatus::Undone => "undone",
            ChangeReviewStatus::PartiallyUndone => "partially-undone",
        }
    }

    pub(super) fn parse(value: Option<&Value>) -> Option<Self> {
        let text = value?.as_str()?;
        [Self::Open, Self::Kept, Self::Undone, Self::PartiallyUndone]
            .into_iter()
            .find(|s| *text == s.as_str())
    }
}

/// The manifest of one review; `version` is always 1.
#[derive(Clone, Debug, PartialEq)]
pub struct ChangeReviewRecord {
    pub review_id: String,
    pub project_root: String,
    pub lease_id: JsString,
    pub label: Option<JsString>,
    pub task_id: Option<JsString>,
    pub created_at: f64,
    pub changes: Vec<ReviewedChange>,
    pub history: Option<ReviewedHistory>,
    pub status: ChangeReviewStatus,
    pub resolved_at: Option<f64>,
}

impl ChangeReviewRecord {
    /// The record as its JSON has it.
    pub fn to_value(&self) -> Value {
        let mut o = Object::new();
        o.insert("version", 1.0);
        o.insert("reviewId", self.review_id.as_str());
        o.insert("projectRoot", self.project_root.as_str());
        o.insert("leaseId", self.lease_id.clone());
        if let Some(label) = &self.label {
            o.insert("label", label.clone());
        }
        if let Some(task_id) = &self.task_id {
            o.insert("taskId", task_id.clone());
        }
        o.insert("createdAt", self.created_at);
        o.insert(
            "changes",
            Value::Array(self.changes.iter().map(ReviewedChange::to_value).collect()),
        );
        if let Some(history) = &self.history {
            o.insert("history", history.to_value());
        }
        o.insert("status", self.status.as_str());
        if let Some(at) = self.resolved_at {
            o.insert("resolvedAt", at);
        }
        Value::Object(o)
    }
}

// A review id names a directory inside the project and reaches this module from outside, so it
// is checked rather than trusted.
fixed!(REVIEW_ID, r"^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$", "");

pub fn is_review_id(value: &str) -> bool {
    test(&REVIEW_ID, value).unwrap_or(false) && !value.contains("..")
}

pub fn change_review_root(project_root: &str) -> String {
    path::join(&[&fsx::resolve(&[project_root]), CHANGE_REVIEW_DIRNAME])
}

pub fn change_review_dir(project_root: &str, review_id: &str) -> Result<String> {
    if !is_review_id(review_id) {
        return Err(Error::NotAReviewId(review_id.to_owned()));
    }
    Ok(path::join(&[&change_review_root(project_root), review_id]))
}

/// Where the pre-run copy of `rel` belongs for this review.
pub fn previous_copy_path(project_root: &str, review_id: &str, rel: &str) -> Result<String> {
    Ok(path::join(&[
        &change_review_dir(project_root, review_id)?,
        PREVIOUS_DIR,
        rel,
    ]))
}

/// sha256 of a file's bytes; nothing when it cannot be read.
pub async fn hash_file(file: String) -> Option<String> {
    let bytes = fsx::io(std::fs::read(sb_log::node_fs::named(&file)))
        .await
        .ok()?;
    Some(hash_buffer_hex(&bytes))
}

pub fn hash_buffer_hex(buf: &[u8]) -> String {
    Sha256::digest(buf)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

// base and head are handed to git as arguments: only a full object id is acceptable.
fixed!(COMMIT_SHA, r"^(?:[0-9a-f]{40}|[0-9a-f]{64})$", "");

/// A project-relative path that names something inside the project, and nothing else.
fn is_contained_rel(root: &str, rel: &str) -> bool {
    let bytes = rel.as_bytes();
    let drive = bytes.first().is_some_and(u8::is_ascii_alphabetic) && bytes.get(1) == Some(&b':');
    if rel.is_empty() || path::is_absolute(rel) || drive {
        return false;
    }
    if rel.split(['\\', '/']).any(|part| part == "..") {
        return false;
    }
    is_strictly_inside(root, &fsx::resolve(&[root, rel]), &NATIVE)
}

/// The two places a lease keeps pre-run bytes: this review's copies, and the deletion
/// quarantine.
pub(super) fn previous_copy_roots(root: &str, review_id: &str) -> Result<[String; 2]> {
    Ok([
        path::join(&[&change_review_dir(root, review_id)?, PREVIOUS_DIR]),
        path::join(&[root, ".strada", "lease-conflicts"]),
    ])
}

fn text_of(value: Option<&Value>) -> Option<String> {
    Some(value?.as_str()?.to_string_lossy())
}

/// One entry of a record read back; nothing where it names no path or no known action.
pub(super) fn untrusted_change(
    root: &str,
    review_id: &str,
    raw: &Value,
) -> Result<Option<ReviewedChange>> {
    let (Some(file), Some(action)) = (
        text_of(raw.get("path")),
        raw.get("action")
            .and_then(Value::as_str)
            .and_then(UndoAction::parse),
    ) else {
        return Ok(None);
    };
    let mut change = ReviewedChange::new(file, action);
    if !is_contained_rel(root, &change.path) {
        change.unrecoverable =
            Some("the recorded path is not inside this project, so it is never undone".to_owned());
        return Ok(Some(change));
    }
    let previous = text_of(raw.get("previousPath"));
    if let Some(previous) = &previous {
        let stored = path::is_absolute(previous) && {
            let resolved = fsx::resolve(&[previous]);
            previous_copy_roots(root, review_id)?
                .iter()
                .any(|dir| is_strictly_inside(dir, &resolved, &NATIVE))
        };
        if !stored {
            change.unrecoverable = Some(
                "the recorded previous copy is not in this project's change storage".to_owned(),
            );
            return Ok(Some(change));
        }
    }
    let number = |value: Option<&Value>, key: &str| value?.get(key)?.as_number();
    let stamp = raw.get("publishedStamp");
    change.published_hash = text_of(raw.get("publishedHash"));
    change.published_stamp = match (number(stamp, "m"), number(stamp, "s"), number(stamp, "c")) {
        (Some(m), Some(s), Some(c)) => Some(FileStamp { m, s, c }),
        _ => None,
    };
    change.previous_path = previous;
    change.previous_hash = text_of(raw.get("previousHash"));
    change.previous_bytes = raw.get("previousBytes").and_then(Value::as_number);
    change.unrecoverable = text_of(raw.get("unrecoverable"));
    Ok(Some(change))
}

/// The history of a record read back, when it is one.
pub(super) fn history_of(value: Option<&Value>) -> Option<ReviewedHistory> {
    let value = value?;
    let sha = |key: &str| {
        let text = text_of(value.get(key))?;
        test(&COMMIT_SHA, &text).unwrap_or(false).then_some(text)
    };
    let texts = |key: &str| {
        value
            .get(key)?
            .as_array()?
            .iter()
            .map(|x| text_of(Some(x)))
            .collect::<Option<Vec<_>>>()
    };
    Some(ReviewedHistory {
        base: sha("base")?,
        head: sha("head")?,
        commits: texts("commits")?,
        paths: texts("paths")?,
        raw: Some(value.clone()),
    })
}
