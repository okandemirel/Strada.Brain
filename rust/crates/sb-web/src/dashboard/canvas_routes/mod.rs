//! `dashboard/canvas-routes.ts`: `/api/canvas/*`. Reading and saving a canvas are here; the
//! project listing, the export and the delete (owner list W10-10) are in [`listing`].
//!
//! The portal keys every canvas by the browser's profile id, so a row is one identity's work.
//! Its owner is the stored `user_id`, else the session it is keyed by; the caller is the
//! verified profile pair, never a claimed header or body field.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::{self, Value};
use sb_log::{Meta, get_logger, get_logger_safe};
use sb_rt::start;
use sb_security::channels::web::instance_access::{InstanceResource, InstanceSurface};
use sb_security::channels::web::instance_authorization::{
    InstanceAuthorization, ViewerResolution, authorize_instance_request, verified_request_identity,
};

use super::canvas_storage::{
    CANVAS_VERSION_ABSENT, CanvasConflict, CanvasSave, CanvasSaveOutcome, CanvasState,
    CanvasStorage,
};
use super::json_body::read_json_body;
use super::route_segment::safe_decode_segment;
use super::server::answer_dispatch_failure;
use super::server_types::{incoming_headers, object, send_json};
use crate::channels::web::transport::http::{Exchange, Response};

pub mod listing;

const MAX_CANVAS_BODY_BYTES: usize = 1_048_576; // 1 MB: canvas shapes can be large

fn json_response(res: &Response, status: u16, body: &Value) {
    send_json(res, body, status);
}

fn log_meta(entries: &[(&str, Value)]) -> Option<Meta> {
    Some(
        entries
            .iter()
            .map(|(key, value)| (*key, value.clone()))
            .collect(),
    )
}

/// `getLogger().warn(…)`.
fn warn(message: &str, entries: &[(&str, Value)]) {
    if let Ok(logger) = get_logger() {
        let _ = logger.warn(message, log_meta(entries));
    }
}

fn unavailable(res: &Response, what: &str, why: &str) {
    json_response(
        res,
        503,
        &object([
            ("error", "Identity state unavailable".into()),
            (
                "reason",
                format!(
                    "{what} cannot be established right now: {why}. Refusing rather than guessing."
                )
                .into(),
            ),
            ("code", "unavailable:identity-store".into()),
        ]),
    );
}

/// The connections the canvas may store: an id and the two shape ids it joins.
fn valid_connections(raw: Option<&Value>, session_id: &str) -> Vec<Value> {
    let mut list = match raw {
        Some(Value::String(text)) => json::parse_js(text).unwrap_or(Value::Array(Vec::new())),
        Some(Value::Null | Value::Undefined) | None => Value::Array(Vec::new()),
        Some(other) => other.clone(),
    };
    let Value::Array(list) = &mut list else {
        return Vec::new();
    };
    std::mem::take(list)
        .into_iter()
        .filter(|connection| {
            if !matches!(connection, Value::Object(_) | Value::Array(_)) {
                return false;
            }
            let ok = ["id", "from", "to"]
                .iter()
                .all(|key| connection.get(key).and_then(Value::as_str).is_some());
            if !ok {
                warn(
                    "Filtered invalid canvas connection",
                    &[
                        ("sessionId", session_id.into()),
                        ("connection", connection.clone()),
                    ],
                );
            }
            ok
        })
        .collect()
}

/// Each shape must have at least a string `id` and a string `type`.
fn valid_shapes(raw: Option<&Value>, session_id: &str) -> Vec<Value> {
    let mut raw = match raw {
        Some(Value::String(text)) => json::parse_js(text).unwrap_or(Value::Array(Vec::new())),
        Some(Value::Null | Value::Undefined) | None => Value::Array(Vec::new()),
        Some(other) => other.clone(),
    };
    let Value::Array(shapes) = &mut raw else {
        return Vec::new();
    };
    std::mem::take(shapes)
        .into_iter()
        .filter(|shape| {
            if !matches!(shape, Value::Object(_) | Value::Array(_)) {
                return false;
            }
            let ok = ["id", "type"]
                .iter()
                .all(|key| shape.get(key).and_then(Value::as_str).is_some());
            if !ok {
                warn(
                    "Filtered invalid canvas shape",
                    &[("sessionId", session_id.into()), ("shape", shape.clone())],
                );
            }
            ok
        })
        .collect()
}

/// Non-empty, at most 128 units, no path traversal, no null bytes or backslashes.
fn is_valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && sb_js::len16(id) <= 128
        && !id.contains(['/', '\\', '\0'])
        && !id.contains("..")
}

/// The decoded session id of a segment, or the 400 that answers it.
fn session_of(segment: &str, res: &Response, refusal: &str) -> Option<String> {
    let id = safe_decode_segment(segment).filter(|id| is_valid_session_id(id));
    if id.is_none() {
        json_response(res, 400, &object([("error", refusal.into())]));
    }
    id
}

/// The stored row, or nothing; never a failure.
fn stored_canvas(storage: &CanvasStorage, session_id: &str) -> Option<CanvasState> {
    storage.get_by_session(session_id).ok().flatten()
}

fn column_text(value: &Value) -> Option<String> {
    value.as_str().map(|s| s.to_string_lossy())
}

/// `userId?.trim()`: the owner recorded on a row, if any. A column that holds no text has no
/// `trim`, which the original throws over.
fn row_owner(canvas: &CanvasState) -> Result<Option<String>, AppError> {
    let Some(user) = &canvas.user_id else {
        return Ok(None);
    };
    let Some(user) = column_text(user) else {
        let mut error = AppError::new("stored?.userId?.trim is not a function");
        error.name = "TypeError".to_owned();
        return Err(error);
    };
    let user = sb_js::trim(&user);
    Ok((!user.is_empty()).then(|| user.to_owned()))
}

/// The identity a canvas belongs to. A canvas that does not exist yet belongs to the session
/// the URL names, so a first save works for the identity making it and for nobody else.
fn canvas_owner(storage: &CanvasStorage, session_id: &str) -> Result<String, AppError> {
    let Some(stored) = stored_canvas(storage, session_id) else {
        return Ok(session_id.to_owned());
    };
    let session = || column_text(&stored.session_id).filter(|s| !s.is_empty());
    let owner = row_owner(&stored)?.or_else(session);
    Ok(owner.unwrap_or_else(|| session_id.to_owned()))
}

/// Answer and return false when this caller may not touch the session's canvas.
fn allow_canvas(
    exchange: &Exchange,
    storage: &CanvasStorage,
    session_id: &str,
    what: &str,
) -> bool {
    let owner = match canvas_owner(storage, session_id) {
        Ok(owner) => owner,
        Err(error) => {
            // Thrown past the routes: the server's listener answers.
            answer_dispatch_failure(exchange, &error);
            return false;
        }
    };
    let resource = InstanceResource {
        profile_id: Some(owner),
        chat_id: None,
    };
    let headers = incoming_headers(&exchange.req);
    let decision = match authorize_instance_request(
        Some(&headers),
        InstanceSurface::CanvasState,
        what,
        Some(&resource),
    ) {
        InstanceAuthorization::Unavailable { why } => {
            let _ = get_logger_safe().error(
                "Canvas request refused: the instance's identities cannot be read",
                log_meta(&[("what", what.into()), ("why", why.clone().into())]),
            );
            unavailable(&exchange.res, "whose canvas this is", &why);
            return false;
        }
        InstanceAuthorization::Decision(decision) => decision,
    };
    if decision.allowed {
        return true;
    }
    let _ = get_logger_safe().warn(
        "Canvas request refused by the shared-instance model",
        log_meta(&[
            ("what", what.into()),
            ("code", decision.code.as_str().into()),
            ("reason", decision.reason.clone().into()),
        ]),
    );
    json_response(
        &exchange.res,
        403,
        &object([
            ("error", "Forbidden".into()),
            ("reason", decision.reason.clone().into()),
            ("surface", decision.surface.as_str().into()),
            ("code", decision.code.as_str().into()),
        ]),
    );
    false
}

/// `/^\/api\/canvas\/([^/?]+)(?:\?.*)?$/`.
fn session_segment(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("/api/canvas/")?;
    let segment = rest.split_once('?').map_or(rest, |(segment, _)| segment);
    (!segment.is_empty() && !segment.contains('/')).then_some(segment)
}

fn get_canvas(exchange: &Exchange, storage: &CanvasStorage, segment: &str) {
    let res = &exchange.res;
    let Some(session_id) = session_of(segment, res, "Invalid session id") else {
        return;
    };
    let what = format!("GET /api/canvas/{session_id}");
    if !allow_canvas(exchange, storage, &session_id, &what) {
        return;
    }
    match storage.get_by_session(&session_id) {
        Ok(state) => {
            let canvas = state.map_or(Value::Null, |state| {
                let mut canvas = state.to_object();
                if canvas.get("version") == Some(&Value::Null) {
                    canvas.insert("version", Value::Number(1.0));
                }
                Value::Object(canvas)
            });
            json_response(res, 200, &object([("canvas", canvas)]));
        }
        Err(_) => json_response(
            res,
            500,
            &object([("error", "Failed to retrieve canvas".into())]),
        ),
    }
}

/// `undefined`, or a whole number from [`CANVAS_VERSION_ABSENT`] up; `Err` for the rest.
fn save_version(value: Option<&Value>) -> Result<Option<f64>, ()> {
    match value {
        None | Some(Value::Undefined) => Ok(None),
        Some(Value::Number(n)) if n.fract() == 0.0 && *n >= CANVAS_VERSION_ABSENT => Ok(Some(*n)),
        Some(_) => Err(()),
    }
}

/// The write a parsed body asks for.
fn apply_save(
    res: &Response,
    storage: &CanvasStorage,
    session_id: &str,
    viewer: Option<String>,
    parsed: &Value,
) {
    let Ok(version) = save_version(parsed.get("version")) else {
        json_response(
            res,
            400,
            &object([
                ("error", "Invalid version".into()),
                ("sessionId", session_id.into()),
            ]),
        );
        return;
    };
    let now = sb_rt::date_now();
    let shapes = valid_shapes(parsed.get("shapes"), session_id);

    // The row that is authorized is the row that is written: the primary key comes from the
    // row this session has, or from the session itself, never from the body.
    let id = stored_canvas(storage, session_id)
        .map(|stored| stored.id)
        .filter(|id| !matches!(id, Value::Null | Value::Undefined))
        .unwrap_or_else(|| session_id.into());
    let viewport = match parsed.get("viewport") {
        Some(text @ Value::String(_)) => Some(text.clone()),
        Some(other) if json::truthy(other) => {
            Some(json::stringify(other).unwrap_or_default().into())
        }
        _ => None,
    };
    let connections = valid_connections(parsed.get("connections"), session_id);
    let state = CanvasSave {
        id,
        session_id: session_id.to_owned(),
        user_id: viewer,
        project_fingerprint: parsed.get("projectFingerprint").cloned(),
        shapes: json::stringify(&Value::Array(shapes)).unwrap_or_default(),
        connections: json::stringify(&Value::Array(connections)).unwrap_or_default(),
        viewport,
        version,
        created_at: match parsed.get("createdAt") {
            None | Some(Value::Null | Value::Undefined) => Value::Number(now),
            Some(created) => created.clone(),
        },
        updated_at: now,
    };

    match storage.save(state) {
        // The ack carries the version of this write.
        Ok(CanvasSaveOutcome::Ok(version)) => json_response(
            res,
            200,
            &object([
                ("status", "saved".into()),
                ("sessionId", session_id.into()),
                ("version", Value::Number(version)),
            ]),
        ),
        // Both conflicts leave the client's work unsaved rather than overwriting.
        Ok(CanvasSaveOutcome::Refused(reason)) => {
            let error = match reason {
                CanvasConflict::AlreadyExists => "Canvas already exists",
                CanvasConflict::VersionConflict => "Version conflict",
            };
            json_response(
                res,
                409,
                &object([("error", error.into()), ("sessionId", session_id.into())]),
            );
        }
        Err(_) => json_response(
            res,
            500,
            &object([("error", "Failed to save canvas".into())]),
        ),
    }
}

fn put_canvas(exchange: &Exchange, storage: &Rc<CanvasStorage>, segment: &str) {
    let res = &exchange.res;
    let Some(session_id) = session_of(segment, res, "Invalid session id") else {
        return;
    };
    let what = format!("PUT /api/canvas/{session_id}");
    if !allow_canvas(exchange, storage, &session_id, &what) {
        return;
    }
    // The owner of what this writes is the identity the request PROVES.
    let headers = incoming_headers(&exchange.req);
    let viewer = match verified_request_identity(Some(&headers)) {
        ViewerResolution::Unavailable { why } => {
            unavailable(res, "whose canvas this would be", &why);
            return;
        }
        ViewerResolution::Viewer { viewer } => viewer,
    };
    let (body, res, storage) = (exchange.body.clone(), res.clone(), storage.clone());
    drop(start(async move {
        let Some(parsed) = read_json_body(&body, &res, MAX_CANVAS_BODY_BYTES).await else {
            return;
        };
        if json::truthy(&parsed) {
            apply_save(&res, &storage, &session_id, viewer, &parsed);
        }
    }));
}

/// Handle `/api/canvas/*`. `false` when the request is not this module's.
pub fn handle_canvas_route(
    url: &str,
    method: &str,
    exchange: &Exchange,
    canvas_storage: Option<&Rc<CanvasStorage>>,
) -> bool {
    if !url.starts_with("/api/canvas") {
        return false;
    }
    let res = &exchange.res;
    let Some(storage) = canvas_storage else {
        json_response(
            res,
            503,
            &object([("error", "Canvas storage not available".into())]),
        );
        return true;
    };
    if listing::handle_project_or_export(url, method, exchange, storage) {
        return true;
    }
    if let Some(segment) = session_segment(url) {
        if method == "GET" {
            get_canvas(exchange, storage, segment);
            return true;
        }
        if method == "PUT" {
            put_canvas(exchange, storage, segment);
            return true;
        }
    }
    if listing::handle_delete(url, method, exchange, storage) {
        return true;
    }
    // No match within /api/canvas.
    json_response(
        res,
        404,
        &object([("error", "Canvas endpoint not found".into())]),
    );
    true
}
