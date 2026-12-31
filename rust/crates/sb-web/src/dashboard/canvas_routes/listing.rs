//! Owner list W10-10: listing a project's canvases, exporting one and deleting one.

use sb_contracts::AppError;
use sb_js::json::{self, Value};
use sb_log::{Meta, get_logger};
use sb_security::channels::web::instance_access::{InstanceResource, InstanceSurface};
use sb_security::channels::web::instance_authorization::{
    InstanceAuthorization, ViewerResolution, authorize_instance_request, verified_request_identity,
};

use super::super::canvas_storage::{CanvasState, CanvasStorage, blob_bytes};
use super::super::route_segment::safe_decode_segment;
use super::super::server_types::{incoming_headers, object};
use super::{
    allow_canvas, column_text, is_valid_session_id, json_response, row_owner, session_of,
    unavailable,
};
use crate::channels::web::transport::http::Exchange;

/// The listing route, named once for the refusal reasons.
const PROJECT_LISTING: &str = "/api/canvas/project";

/// `${column}`: a column as a template writes it.
fn template_text(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Number(n) => sb_js::number::number_to_string(*n),
        other => match blob_bytes(other) {
            Some(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            None => column_text(other).unwrap_or_default(),
        },
    }
}

/// `JSON.parse` of a column.
fn parse_column(value: &Value) -> Result<Value, String> {
    let text = match value {
        Value::String(text) => text.clone(),
        Value::Number(n) => sb_js::number::number_to_string(*n).into(),
        other => match blob_bytes(other) {
            Some(bytes) => String::from_utf8_lossy(&bytes).into_owned().into(),
            None => json::stringify(other).unwrap_or_default().into(),
        },
    };
    json::parse_js(&text).map_err(|e| e.to_string())
}

fn list_project(exchange: &Exchange, storage: &CanvasStorage, segment: &str) {
    let res = &exchange.res;
    let fingerprint = safe_decode_segment(segment).filter(|f| is_valid_session_id(f));
    let Some(fingerprint) = fingerprint else {
        json_response(
            res,
            400,
            &object([("error", "Invalid project fingerprint".into())]),
        );
        return;
    };
    // A listing is scoped, not refused: a caller sees only the rows it may.
    let headers = incoming_headers(&exchange.req);
    if let ViewerResolution::Unavailable { why } = verified_request_identity(Some(&headers)) {
        unavailable(res, "whose canvases these are", &why);
        return;
    }
    let may_see = |canvas: &CanvasState| -> Result<bool, AppError> {
        let session = column_text(&canvas.session_id).unwrap_or_default();
        let resource = InstanceResource {
            profile_id: Some(row_owner(canvas)?.unwrap_or_else(|| session.clone())),
            chat_id: None,
        };
        Ok(matches!(
            authorize_instance_request(
                Some(&headers),
                InstanceSurface::CanvasState,
                &format!(
                    "GET {PROJECT_LISTING} {}",
                    template_text(&canvas.session_id)
                ),
                Some(&resource),
            ),
            InstanceAuthorization::Decision(decision) if decision.allowed
        ))
    };
    let seen = storage
        .list_by_project(&fingerprint)
        .ok()
        .and_then(|canvases| {
            let mut seen = Vec::new();
            for canvas in canvases {
                if may_see(&canvas).ok()? {
                    seen.push(Value::Object(canvas.to_object()));
                }
            }
            Some(seen)
        });
    match seen {
        Some(canvases) => {
            json_response(res, 200, &object([("canvases", Value::Array(canvases))]));
        }
        None => json_response(
            res,
            500,
            &object([("error", "Failed to list canvases".into())]),
        ),
    }
}

fn export(exchange: &Exchange, storage: &CanvasStorage, segment: &str) {
    let res = &exchange.res;
    let Some(session_id) = session_of(segment, res, "Invalid session id") else {
        return;
    };
    let what = format!("POST /api/canvas/{session_id}/export");
    if !allow_canvas(exchange, storage, &session_id, &what) {
        return;
    }
    let failed = || {
        json_response(
            res,
            500,
            &object([("error", "Failed to export canvas".into())]),
        );
    };
    let state = match storage.get_by_session(&session_id) {
        Ok(Some(state)) => state,
        Ok(None) => {
            json_response(res, 404, &object([("error", "Canvas not found".into())]));
            return;
        }
        Err(_) => {
            failed();
            return;
        }
    };
    // Parsed and written again, for clean JSON.
    let shapes = match parse_column(&state.shapes) {
        Ok(shapes) => shapes,
        Err(error) => {
            let Ok(logger) = get_logger() else {
                failed();
                return;
            };
            let mut meta = Meta::new();
            meta.insert("sessionId", Value::from(session_id.as_str()));
            meta.insert("error", Value::from(error));
            let _ = logger.error("Corrupted canvas state", Some(meta));
            json_response(
                res,
                500,
                &object([
                    ("error", "Corrupted canvas state".into()),
                    ("sessionId", session_id.into()),
                ]),
            );
            return;
        }
    };
    let connections = if json::truthy(&state.connections) {
        parse_column(&state.connections).unwrap_or(Value::Array(Vec::new()))
    } else {
        Value::Array(Vec::new())
    };
    let viewport = match &state.viewport {
        Some(viewport) if json::truthy(viewport) => match parse_column(viewport) {
            Ok(viewport) => viewport,
            Err(_) => {
                failed();
                return;
            }
        },
        _ => Value::Null,
    };
    json_response(
        res,
        200,
        &object([
            ("sessionId", state.session_id.clone()),
            ("shapes", shapes),
            ("connections", connections),
            ("viewport", viewport),
            ("exportedAt", Value::Number(sb_rt::date_now())),
        ]),
    );
}

/// The routes the original tries before a canvas is read or saved.
pub(super) fn handle_project_or_export(
    url: &str,
    method: &str,
    exchange: &Exchange,
    storage: &CanvasStorage,
) -> bool {
    if method == "GET"
        && let Some(rest) = url.strip_prefix("/api/canvas/project/")
    {
        let segment = rest.split_once('?').map_or(rest, |(segment, _)| segment);
        if !segment.is_empty() && !segment.contains('/') {
            list_project(exchange, storage, segment);
            return true;
        }
    }
    if method == "POST"
        && let Some(segment) = url
            .strip_prefix("/api/canvas/")
            .and_then(|rest| rest.strip_suffix("/export"))
            .filter(|segment| !segment.is_empty() && !segment.contains(['/', '?']))
    {
        export(exchange, storage, segment);
        return true;
    }
    false
}

/// `DELETE /api/canvas/:sessionId`.
pub(super) fn handle_delete(
    url: &str,
    method: &str,
    exchange: &Exchange,
    storage: &CanvasStorage,
) -> bool {
    let segment = url
        .strip_prefix("/api/canvas/")
        .filter(|segment| !segment.is_empty() && !segment.contains(['/', '?']));
    let (true, Some(segment)) = (method == "DELETE", segment) else {
        return false;
    };
    let res = &exchange.res;
    let Some(session_id) = session_of(segment, res, "Invalid session id") else {
        return true;
    };
    let what = format!("DELETE /api/canvas/{session_id}");
    if !allow_canvas(exchange, storage, &session_id, &what) {
        return true;
    }
    match storage.delete(&session_id) {
        Ok(deleted) => json_response(
            res,
            200,
            &object([
                (
                    "status",
                    if deleted { "deleted" } else { "not_found" }.into(),
                ),
                ("sessionId", session_id.into()),
            ]),
        ),
        Err(_) => json_response(
            res,
            500,
            &object([("error", "Failed to delete canvas".into())]),
        ),
    }
    true
}
