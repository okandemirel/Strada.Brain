//! `dashboard/change-review-routes.ts`: the newest change review, one review previewed, and
//! the user's keep or undo decisions.
//!
//! A keep or a revert writes the project and moves its git HEAD, so the caller is judged
//! against the instance's identities. Decisions are applied to a review as a whole; a set
//! that would undo some of its ready entries is refused and touches nothing.

use std::collections::HashSet;
use std::future::ready;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::{Meta, get_logger_safe};
use sb_records::tasks::chat_work_store::chat_work_store;
use sb_rt::{date_now, detach, start};
use sb_security::channels::web::instance_access::InstanceSurface;
use sb_security::channels::web::instance_authorization::{
    InstanceAuthorization, authorize_instance_request,
};
use sb_workspace::agents::multi::workspace_change_review::{
    ChangeReviewRecord, ChangeReviewStatus, Decision, OnBlocked, RecordedDecision,
    RecordedDecisionOutcome, UndoEntryState, UndoOptions, UndoPreview, UndoStatus, apply_undo,
    is_review_id, keep_changes_exclusive, list_change_reviews, preview_record, preview_undo,
    read_change_review, read_decision_outcome, write_decision_outcome,
};

use super::json_body::read_json_body;
use super::route_segment::safe_decode_segment;
use super::server_daemon_routes::{template, truthy};
use super::server_types::{RouteContext, answer, incoming_headers, object};
use crate::channels::web::transport::http::{Exchange, Response};

/// Route prefix. Matched before the file explorer routes, which answer 404 to the rest.
pub const CHANGE_REVIEW_ROUTE_PREFIX: &str = "/api/workspace/change-review";

const MAX_BODY_BYTES: usize = 32_768;
const MAX_DECISIONS: usize = 2000;

const NO_CACHE_HEADERS: [(&str, &str); 3] = [
    ("Content-Type", "application/json"),
    ("Cache-Control", "no-store, no-cache, must-revalidate"),
    ("Pragma", "no-cache"),
];

fn json_response(res: &Response, status: u16, body: &Value) {
    // A constant header cannot be refused.
    let _ = answer(res, status, &NO_CACHE_HEADERS, body);
}

fn error_response(res: &Response, status: u16, error: impl Into<Value>) {
    json_response(res, status, &object([("error", error.into())]));
}

fn meta(entries: &[(&str, &str)]) -> Option<Meta> {
    Some(
        entries
            .iter()
            .map(|(key, value)| (*key, Value::from(*value)))
            .collect(),
    )
}

/// Answers and returns false when this caller may not decide. An identity store that cannot
/// be read is a 503, never an empty store.
fn allowed(ex: &Exchange, what: &str) -> bool {
    let headers = incoming_headers(&ex.req);
    let verdict =
        authorize_instance_request(Some(&headers), InstanceSurface::InstanceControl, what, None);
    let decision = match verdict {
        InstanceAuthorization::Unavailable { why } => {
            let _ = get_logger_safe().error(
                "Change-review request refused: the instance's identities cannot be read",
                meta(&[("what", what), ("why", &why)]),
            );
            let reason = format!(
                "who may decide this change review cannot be established right now: {why}. Refusing rather than guessing."
            );
            let body = object([
                ("error", "Identity state unavailable".into()),
                ("reason", reason.into()),
                ("surface", "instance:control".into()),
                ("code", "unavailable:identity-store".into()),
            ]);
            json_response(&ex.res, 503, &body);
            return false;
        }
        InstanceAuthorization::Decision(decision) => decision,
    };
    if decision.allowed {
        return true;
    }
    let _ = get_logger_safe().warn(
        "Change-review request refused",
        meta(&[
            ("what", what),
            ("code", decision.code.as_str()),
            ("reason", &decision.reason),
        ]),
    );
    let body = object([
        ("error", "Forbidden".into()),
        ("reason", decision.reason.into()),
        ("surface", decision.surface.as_str().into()),
        ("code", decision.code.as_str().into()),
    ]);
    json_response(&ex.res, 403, &body);
    false
}

/// Forward slashes, whatever the recording platform used.
pub fn normalize_review_path(path: &str) -> String {
    let forward = path.replace('\\', "/");
    match forward.strip_prefix("./") {
        Some(rest) => rest.to_owned(),
        None => forward,
    }
}

/// [`normalize_review_path`] of a path a request names, which may hold a lone surrogate.
fn normalize_asked_path(path: &JsString) -> JsString {
    let slash = |unit: &u16| if *unit == 0x5c { 0x2f } else { *unit };
    let mut units: Vec<u16> = path.units().iter().map(slash).collect();
    if units.starts_with(&[0x2e, 0x2f]) {
        units.drain(..2);
    }
    JsString::from_units(units)
}

fn normalized(paths: &[String]) -> Value {
    Value::Array(
        paths
            .iter()
            .map(|p| normalize_review_path(p).into())
            .collect(),
    )
}

fn strings(paths: &[String]) -> Value {
    Value::Array(paths.iter().map(|p| p.as_str().into()).collect())
}

/// A preview with every path in the portal's form.
fn portable_preview(preview: &UndoPreview) -> Value {
    let count = |n: usize| Value::Number(n as f64);
    let entries = preview
        .entries
        .iter()
        .map(|entry| {
            let mut out = Object::new();
            out.insert("path", normalize_review_path(&entry.path));
            out.insert("action", entry.action.as_str());
            out.insert("state", entry.state.as_str());
            if let Some(detail) = &entry.detail {
                out.insert("detail", detail.as_str());
            }
            if let Some(bytes) = entry.bytes {
                out.insert("bytes", bytes);
            }
            Value::Object(out)
        })
        .collect();
    let history = preview.history.as_ref().map_or(Value::Null, |history| {
        let mut out = Object::new();
        out.insert("base", history.base.as_str());
        out.insert("head", history.head.as_str());
        out.insert("commits", count(history.commits));
        out.insert("state", history.state.as_str());
        if let Some(detail) = &history.detail {
            out.insert("detail", detail.as_str());
        }
        Value::Object(out)
    });
    let mut out = Object::new();
    out.insert("reviewId", preview.review_id.as_str());
    out.insert("status", preview.status.as_str());
    if let Some(label) = &preview.label {
        out.insert("label", label.clone());
    }
    out.insert("createdAt", preview.created_at);
    out.insert("entries", Value::Array(entries));
    out.insert("ready", count(preview.ready));
    out.insert("changedSince", count(preview.changed_since));
    out.insert("unrecoverable", count(preview.unrecoverable));
    out.insert("alreadyUndone", count(preview.already_undone));
    out.insert("history", history);
    out.insert("complete", Value::Bool(preview.complete));
    Value::Object(out)
}

/// `DecisionInput`.
struct Asked {
    path: JsString,
    decision: Decision,
}

/// The decisions, validated, or the error to answer with.
fn parse_decisions(body: &Value) -> Result<Vec<Asked>, JsString> {
    let raw = body.as_object().and_then(|o| o.get("decisions"));
    let Some(raw) = raw.and_then(Value::as_array).filter(|r| !r.is_empty()) else {
        return Err("Missing decisions".into());
    };
    if raw.len() > MAX_DECISIONS {
        return Err(format!("Too many decisions (max {MAX_DECISIONS})").into());
    }
    let mut seen = HashSet::new();
    let mut decisions = Vec::new();
    for entry in raw {
        let member = |name: &str| entry.as_object().and_then(|o| o.get(name));
        let text = member("path").and_then(Value::as_str);
        let path = text.map_or_else(JsString::default, normalize_asked_path);
        let decision = member("decision")
            .and_then(Value::as_str)
            .map(JsString::to_string_lossy);
        if path.is_empty() {
            return Err("Every decision needs a path".into());
        }
        let decision = match decision.as_deref() {
            Some("keep") => Decision::Keep,
            Some("undo") => Decision::Undo,
            _ => return Err(about("Unknown decision for ", &path)),
        };
        if !seen.insert(path.clone()) {
            return Err(about("Two decisions for ", &path));
        }
        decisions.push(Asked { path, decision });
    }
    Ok(decisions)
}

fn about(text: &str, path: &JsString) -> JsString {
    let mut out = JsString::from(text);
    out.push(path);
    out
}

/// The same decisions, in a comparable order: a retry is a set, not a sequence.
fn decision_key(
    decisions: impl Iterator<Item = (JsString, Decision)>,
    on_blocked: &JsString,
) -> JsString {
    let entry = |(mut path, decision): (JsString, Decision)| {
        path.push_str("=");
        path.push_str(decision.as_str());
        path
    };
    let mut entries: Vec<JsString> = decisions.map(entry).collect();
    entries.sort_by(|a, b| a.units().cmp(b.units()));
    let mut units = on_blocked.units().to_vec();
    for entry in entries {
        units.push(u16::from(b'\n'));
        units.extend_from_slice(entry.units());
    }
    JsString::from_units(units)
}

/// `body.onBlocked ?? "refuse"`, as a template prints it.
fn on_blocked_text(on_blocked: &Value) -> Result<JsString, AppError> {
    match on_blocked {
        Value::Null | Value::Undefined => Ok(JsString::from("refuse")),
        other => template(other),
    }
}

/// The answer this review already gave to exactly these decisions. A different set is not a
/// retry and is applied as usual.
fn replayed_outcome(
    record: &ChangeReviewRecord,
    decisions: &[Asked],
    on_blocked: &Value,
) -> Result<Option<Value>, AppError> {
    let Some(previous) = read_decision_outcome(&record.project_root, &record.review_id) else {
        return Ok(None);
    };
    let members: Vec<(JsString, Value)> = match &previous.response {
        Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(at, v)| (JsString::from(at.to_string()), v.clone()))
            .collect(),
        _ => return Ok(None),
    };
    let before = JsString::from(previous.on_blocked.map_or("refuse", OnBlocked::as_str));
    let recorded = previous.decisions.iter();
    // The record's own text: `path` holds no lone surrogate.
    let recorded = recorded.map(|d| {
        let raw = d.raw.as_ref().and_then(|raw| raw.get("path")?.as_str());
        let path = raw.cloned().unwrap_or_else(|| d.path.as_str().into());
        (path, d.decision)
    });
    let asked = decisions.iter().map(|d| (d.path.clone(), d.decision));
    if decision_key(recorded, &before) != decision_key(asked, &on_blocked_text(on_blocked)?) {
        return Ok(None);
    }
    let mut out = Object::new();
    for (key, value) in members {
        out.insert(key, value);
    }
    out.insert("replayed", Value::Bool(true));
    out.insert("decidedAt", previous.at);
    Ok(Some(Value::Object(out)))
}

/// Writes down what a decision was told, so a lost answer can be recovered.
fn remember_outcome(
    record: &ChangeReviewRecord,
    decisions: &[RecordedDecision],
    on_blocked: &Value,
    response: &Value,
) {
    let outcome = RecordedDecisionOutcome {
        review_id: record.review_id.clone(),
        at: date_now(),
        decisions: decisions.to_vec(),
        on_blocked: match on_blocked
            .as_str()
            .map(JsString::to_string_lossy)
            .as_deref()
        {
            Some("refuse") => Some(OnBlocked::Refuse),
            Some("skip") => Some(OnBlocked::Skip),
            _ => None,
        },
        response: response.clone(),
    };
    // The decision is already applied; failing the request now would be a worse lie than
    // losing the replay.
    if let Err(error) = write_decision_outcome(&record.project_root, &outcome) {
        let _ = get_logger_safe().warn(
            "The change-review decision outcome could not be stored",
            meta(&[
                ("reviewId", &record.review_id),
                ("error", &format!("Error: {error}")),
            ]),
        );
    }
}

/// The recorded review, or `None` once the caller has been answered. An id that is not one
/// never reaches the file helpers.
fn load_review(project_root: &str, review_id: &str, res: &Response) -> Option<ChangeReviewRecord> {
    if !is_review_id(review_id) {
        error_response(res, 400, "Not a change review id");
        return None;
    }
    let record = read_change_review(project_root, review_id);
    if record.is_none() {
        no_review(res, review_id);
    }
    record
}

fn no_review(res: &Response, review_id: &str) {
    let error = format!("No change review named {review_id} in this project");
    error_response(res, 404, error);
}

/// Handles `/api/workspace/change-review*`. True when it answered or will answer.
pub fn handle_change_review_route(
    url: &str,
    method: &str,
    ex: &Exchange,
    ctx: &Rc<RouteContext>,
) -> bool {
    if !url.starts_with(CHANGE_REVIEW_ROUTE_PREFIX) {
        return false;
    }
    let res = &ex.res;
    let project_root = ctx.project_root.clone().filter(|p| !p.is_empty());
    let Some(project_root) = project_root else {
        error_response(res, 400, "Project path not configured");
        return true;
    };
    let path = url.split('?').next().unwrap_or(url);
    let get = method == "GET";

    if get && path == CHANGE_REVIEW_ROUTE_PREFIX {
        if allowed(ex, &format!("GET {path}")) {
            newest(res.clone(), project_root);
        }
        return true;
    }

    let rest = path
        .strip_prefix(CHANGE_REVIEW_ROUTE_PREFIX)
        .and_then(|rest| rest.strip_prefix('/'));
    let segment = |s: &&str| !s.is_empty() && !s.contains('/');
    if get && let Some(one) = rest.filter(segment) {
        match safe_decode_segment(one).filter(|id| is_review_id(id)) {
            None => error_response(res, 400, "Not a change review id"),
            Some(review_id) => {
                if allowed(ex, &format!("GET {path}")) {
                    one_review(res.clone(), project_root, review_id);
                }
            }
        }
        return true;
    }

    let decided = rest
        .and_then(|rest| rest.strip_suffix("/decisions"))
        .filter(segment);
    if let Some(one) = decided {
        if method != "POST" {
            error_response(res, 405, "Method Not Allowed");
        } else {
            match safe_decode_segment(one) {
                None => error_response(res, 400, "Not a change review id"),
                Some(review_id) => {
                    if allowed(ex, &format!("POST {path}")) {
                        decide(ex.clone(), ctx.clone(), project_root, review_id);
                    }
                }
            }
        }
        return true;
    }

    error_response(res, 404, "Change-review endpoint not found");
    true
}

/// The newest unresolved review: a decided one is history, and offering it again would
/// invite a second undo.
fn newest(res: Response, project_root: String) {
    detach("change review listing", async move {
        let records = list_change_reviews(&project_root);
        let total = records.len();
        let record = records
            .into_iter()
            .find(|r| r.status == ChangeReviewStatus::Open);
        let review = match record {
            None => Ok(Value::Null),
            Some(record) => start(preview_record(record, UndoOptions::default()))
                .await
                .map(|preview| portable_preview(&preview)),
        };
        match review {
            Ok(review) => {
                let body = object([("review", review), ("total", (total as f64).into())]);
                json_response(&res, 200, &body);
            }
            Err(error) => {
                let _ = get_logger_safe().error(
                    "Change-review listing failed",
                    meta(&[("error", &format!("Error: {error}"))]),
                );
                error_response(&res, 500, "Failed to read the change reviews");
            }
        }
        Ok(())
    });
}

fn one_review(res: Response, project_root: String, review_id: String) {
    detach("change review preview", async move {
        let preview = start(preview_undo(
            project_root,
            review_id.clone(),
            UndoOptions::default(),
        ))
        .await;
        match preview {
            Ok(None) => no_review(&res, &review_id),
            Ok(Some(preview)) => {
                let body = object([("review", portable_preview(&preview))]);
                json_response(&res, 200, &body);
            }
            Err(error) => {
                let _ = get_logger_safe().error(
                    "Change-review preview failed",
                    meta(&[
                        ("reviewId", &review_id),
                        ("error", &format!("Error: {error}")),
                    ]),
                );
                error_response(&res, 500, "Failed to preview the change review");
            }
        }
        Ok(())
    });
}

fn decide(ex: Exchange, ctx: Rc<RouteContext>, project_root: String, review_id: String) {
    detach("change review decisions", async move {
        let res = &ex.res;
        let Some(body) = read_json_body(&ex.body, res, MAX_BODY_BYTES).await else {
            return Ok(());
        };
        if matches!(body, Value::Null) {
            return Ok(());
        }
        let Some(record) = load_review(&project_root, &review_id, res) else {
            return Ok(());
        };
        let decisions = match parse_decisions(&body) {
            Ok(decisions) => decisions,
            Err(error) => {
                error_response(res, 400, error);
                return Ok(());
            }
        };
        let on_blocked = body
            .as_object()
            .and_then(|o| o.get("onBlocked"))
            .cloned()
            .unwrap_or(Value::Undefined);
        let applied = match replayed_outcome(&record, &decisions, &on_blocked) {
            Ok(Some(replay)) => {
                json_response(res, 200, &replay);
                Ok(())
            }
            Ok(None) => {
                start(apply_decisions(
                    ctx,
                    record,
                    decisions,
                    on_blocked,
                    res.clone(),
                ))
                .await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = applied {
            let _ = get_logger_safe().error(
                "Change-review decisions failed",
                meta(&[
                    ("reviewId", &review_id),
                    ("error", &format!("{}: {}", error.name, error.message)),
                ]),
            );
            error_response(res, 500, "Failed to apply the change-review decisions");
        }
        Ok(())
    });
}

fn failed(error: impl std::fmt::Display) -> AppError {
    AppError::new(error.to_string())
}

fn answered(
    review_id: &str,
    outcome: &str,
    lists: [Value; 4],
    moved: bool,
    review: Value,
) -> Value {
    let [applied, kept, failed, left_over] = lists;
    object([
        ("reviewId", review_id.into()),
        ("outcome", outcome.into()),
        ("applied", applied),
        ("kept", kept),
        ("failed", failed),
        ("leftOver", left_over),
        ("historyMoved", Value::Bool(moved)),
        ("review", review),
    ])
}

fn as_a_whole(
    res: &Response,
    error: &str,
    reason: String,
    review_id: &str,
    paths: &[String],
    review: Value,
) {
    let body = object([
        ("error", error.into()),
        ("reason", reason.into()),
        ("reviewId", review_id.into()),
        ("paths", strings(paths)),
        ("review", review),
    ]);
    json_response(res, 409, &body);
}

fn first_twenty(paths: &[String]) -> String {
    paths[..paths.len().min(20)].join(", ")
}

/// Applies one coherent set of decisions, or refuses without touching anything.
async fn apply_decisions(
    ctx: Rc<RouteContext>,
    record: ChangeReviewRecord,
    asked: Vec<Asked>,
    on_blocked: Value,
    res: Response,
) -> Result<(), AppError> {
    let res = &res;
    let preview = start(preview_record(record.clone(), UndoOptions::default()))
        .await
        .map_err(failed)?;
    let known: HashSet<String> = preview
        .entries
        .iter()
        .map(|e| normalize_review_path(&e.path))
        .collect();
    let known_path = |path: &JsString| known.iter().any(|k| *path == **k);
    let unknown: Vec<Value> = asked
        .iter()
        .filter(|d| !known_path(&d.path))
        .map(|d| d.path.clone().into())
        .collect();
    if !unknown.is_empty() {
        let body = object([
            (
                "error",
                "Decisions name paths that are not in this review".into(),
            ),
            ("reviewId", record.review_id.as_str().into()),
            ("paths", Value::Array(unknown)),
            ("review", portable_preview(&preview)),
        ]);
        json_response(res, 409, &body);
        return Ok(());
    }

    let recorded = |d: &Asked| RecordedDecision {
        path: d.path.to_string_lossy(),
        decision: d.decision,
        raw: None,
    };
    let decisions: Vec<RecordedDecision> = asked.iter().map(recorded).collect();
    let chosen = |wanted: Decision| -> Vec<String> {
        decisions
            .iter()
            .filter(|d| d.decision == wanted)
            .map(|d| d.path.clone())
            .collect()
    };
    let undo_paths: HashSet<String> = chosen(Decision::Undo).into_iter().collect();
    let keep_paths = chosen(Decision::Keep);
    let entry_paths = |wanted: &dyn Fn(UndoEntryState) -> bool| -> Vec<String> {
        preview
            .entries
            .iter()
            .filter(|e| wanted(e.state))
            .map(|e| normalize_review_path(&e.path))
            .collect()
    };

    if undo_paths.is_empty() {
        // Keeping resolves the whole review too.
        let mut uncovered = entry_paths(&|state| state != UndoEntryState::AlreadyUndone);
        uncovered.retain(|p| !keep_paths.contains(p));
        if !uncovered.is_empty() {
            let reason = format!(
                "keeping this change resolves the whole review, and {} path(s) from the same run have not been decided ({}). Decide those too.",
                uncovered.len(),
                first_twenty(&uncovered)
            );
            as_a_whole(
                res,
                "A change review is decided as a whole",
                reason,
                &record.review_id,
                &uncovered,
                portable_preview(&preview),
            );
            return Ok(());
        }
        // Keeping changes no file: the run's bytes are on disk already.
        let kept = start(keep_changes_exclusive(
            record.project_root.clone(),
            record.review_id.clone(),
        ))
        .await
        .map_err(failed)?;
        let Some(kept) = kept else {
            no_review(res, &record.review_id);
            return Ok(());
        };
        let after = start(preview_record(kept, UndoOptions::default()))
            .await
            .map_err(failed)?;
        let lists = [
            strings(&keep_paths),
            strings(&keep_paths),
            Value::Array(Vec::new()),
            Value::Array(Vec::new()),
        ];
        let response = answered(
            &record.review_id,
            "kept",
            lists,
            false,
            portable_preview(&after),
        );
        remember_outcome(&record, &decisions, &on_blocked, &response);
        json_response(res, 200, &response);
        return Ok(());
    }

    if !keep_paths.is_empty() {
        let reason = format!(
            "this review cannot keep {} path(s) and undo {}: the undo restores the run's whole change set, the previous copies and the git history together. Decide the same way for every path.",
            keep_paths.len(),
            undo_paths.len()
        );
        as_a_whole(
            res,
            "A change review is undone as a whole",
            reason,
            &record.review_id,
            &keep_paths,
            portable_preview(&preview),
        );
        return Ok(());
    }

    // Every entry an undo would touch has to be one the user asked to undo.
    let skip_asked = on_blocked
        .as_str()
        .is_some_and(|t| t == &JsString::from("skip"));
    let mut uncovered = entry_paths(&|state| {
        if skip_asked {
            state == UndoEntryState::Ready
        } else {
            state != UndoEntryState::AlreadyUndone
        }
    });
    uncovered.retain(|p| !undo_paths.contains(p));
    if !uncovered.is_empty() {
        let reason = format!(
            "undoing the paths you rejected would also put back {} other path(s) from the same run ({}). Reject those too, or keep the change.",
            uncovered.len(),
            first_twenty(&uncovered)
        );
        as_a_whole(
            res,
            "A change review is undone as a whole",
            reason,
            &record.review_id,
            &uncovered,
            portable_preview(&preview),
        );
        return Ok(());
    }

    // The undo refuses only for exactly "refuse"; any other truthy value behaves as "skip".
    let refuse = !truthy(&on_blocked)
        || on_blocked
            .as_str()
            .is_some_and(|t| t == &JsString::from("refuse"));
    let opts = UndoOptions {
        on_blocked: (!refuse).then_some(OnBlocked::Skip),
        ..UndoOptions::default()
    };
    let result = start(apply_undo(
        record.project_root.clone(),
        record.review_id.clone(),
        opts,
    ))
    .await
    .map_err(failed)?;
    let after = start(preview_undo(
        record.project_root.clone(),
        record.review_id.clone(),
        UndoOptions::default(),
    ))
    .await
    .map_err(failed)?;
    let review = portable_preview(after.as_ref().unwrap_or(&preview));
    if result.status == UndoStatus::Refused {
        // Nothing was touched, so the portal keeps showing the change as published.
        let reason = result.reason.unwrap_or_else(|| {
            JsString::from("the project is not in the state this run left it in")
        });
        let body = object([
            ("error", "The undo was refused".into()),
            ("reason", reason.into()),
            ("reviewId", result.review_id.as_str().into()),
            ("applied", Value::Array(Vec::new())),
            ("kept", normalized(&result.kept)),
            ("failed", normalized(&result.failed)),
            ("review", review),
        ]);
        json_response(res, 409, &body);
        return Ok(());
    }
    // Undoing a change that trust let through takes that trust back.
    let project = ready(sb_log::node_fs::canonicalize(&record.project_root))
        .await
        .map_or_else(
            |_| record.project_root.clone(),
            |p| p.to_string_lossy().into_owned(),
        );
    let applied: Vec<String> = result
        .restored
        .iter()
        .chain(&result.deleted)
        .map(|p| normalize_review_path(p))
        .collect();
    let machine = ctx
        .machine
        .as_ref()
        .ok_or_else(|| AppError::new("No database thread"))?;
    chat_work_store(&machine.world.db)
        .and_then(|store| store.forget_undone(&project, &applied))
        .map_err(failed)?;
    let lists = [
        strings(&applied),
        normalized(&result.kept),
        normalized(&result.failed),
        normalized(&result.left_over),
    ];
    let response = answered(
        &result.review_id,
        result.status.as_str(),
        lists,
        result.history_moved,
        review,
    );
    remember_outcome(&record, &decisions, &on_blocked, &response);
    json_response(res, 200, &response);
    Ok(())
}
