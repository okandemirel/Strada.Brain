//! `dashboard/project-history-routes.ts` (owner list W10-09): the durable project history.
//!
//! `GET /api/workspace/history` lists the newest events the caller may see, and
//! `GET /api/workspace/history/:eventId` answers one. The caller is the verified profile
//! pair and nothing else; a viewer the query string names is refused unless it is that one.
//! Every other method answers 405.

use sb_js::JsString;
use sb_js::json::Value;
use sb_log::{Meta, get_logger_safe};
use sb_records::history::project_history::{
    PROJECT_HISTORY_KINDS, PROJECT_HISTORY_MAX_IDENTITY_LENGTH, ReadProjectHistoryQuery,
    clamp_limit, get_project_history_store, is_project_history_event_id, is_project_history_kind,
};
use sb_security::channels::web::instance_authorization::{
    ViewerResolution, verified_request_viewer,
};

use super::route_segment::safe_decode_segment;
use super::server_types::{RouteContext, answer, incoming_headers, object, search_params};
use crate::channels::web::transport::http::{Exchange, Response};

pub const PROJECT_HISTORY_ROUTE_PREFIX: &str = "/api/workspace/history";

const NO_CACHE_HEADERS: [(&str, &str); 3] = [
    ("Content-Type", "application/json"),
    ("Cache-Control", "no-store, no-cache, must-revalidate"),
    ("Pragma", "no-cache"),
];

fn json_response(res: &Response, status: u16, body: &Value) {
    let _ = answer(res, status, &NO_CACHE_HEADERS, body);
}

fn refuse(res: &Response, status: u16, error: &str) {
    json_response(res, status, &object([("error", error.into())]));
}

fn meta<const N: usize>(members: [(&str, Value); N]) -> Option<Meta> {
    Some(members.into_iter().collect())
}

/// The identity the query string claims, if any. It is only compared with the verified one.
fn claimed_viewer(params: &sb_js::uri::SearchParams) -> Option<JsString> {
    let raw = params
        .get("viewer")
        .or_else(|| params.get("profileId"))
        .or_else(|| params.get("userId"))?;
    let claimed = JsString::from(sb_js::trim(raw));
    (!claimed.is_empty())
        .then(|| claimed.slice(0, Some(PROJECT_HISTORY_MAX_IDENTITY_LENGTH as i64)))
}

/// `?kind=decision&kind=delivery` (or one comma-joined value), validated.
fn read_kinds(params: &sb_js::uri::SearchParams) -> Result<Vec<String>, String> {
    let mut kinds: Vec<String> = Vec::new();
    for entry in params.get_all("kind").flat_map(|value| value.split(',')) {
        let kind = sb_js::trim(entry);
        if kind.is_empty() {
            continue;
        }
        if !is_project_history_kind(&kind.into()) {
            return Err(format!(
                "Unknown history kind {kind} (expected one of {})",
                PROJECT_HISTORY_KINDS.join(", ")
            ));
        }
        if !kinds.iter().any(|seen| seen == kind) {
            kinds.push(kind.to_owned());
        }
    }
    Ok(kinds)
}

/// Handle `GET /api/workspace/history*`. `false` when the URL belongs to another handler.
pub fn handle_project_history_routes(
    url: &str,
    method: &str,
    exchange: &Exchange,
    ctx: &RouteContext,
) -> bool {
    let path = url.split_once('?').map_or(url, |(path, _)| path);
    let Some(rest) = path
        .strip_prefix(PROJECT_HISTORY_ROUTE_PREFIX)
        .filter(|rest| rest.is_empty() || rest.starts_with('/'))
    else {
        return false;
    };
    let res = &exchange.res;
    if method != "GET" {
        refuse(res, 405, "Method Not Allowed");
        return true;
    }

    let rest = rest.strip_prefix('/').unwrap_or(rest);
    let segments: Vec<&str> = if rest.is_empty() {
        Vec::new()
    } else {
        rest.split('/').collect()
    };
    if segments.len() > 1 {
        refuse(res, 404, "Not Found");
        return true;
    }

    // An id is checked before storage is touched: a malformed one never becomes a query.
    let mut event_id = None;
    if let Some(segment) = segments.first() {
        let decoded = safe_decode_segment(segment).filter(|id| is_project_history_event_id(id));
        let Some(decoded) = decoded else {
            refuse(res, 400, "Not a project history event id");
            return true;
        };
        event_id = Some(decoded);
    }

    let params = search_params(url);

    let headers = incoming_headers(&exchange.req);
    let viewer = match verified_request_viewer(Some(&headers)) {
        ViewerResolution::Unavailable { why } => {
            // An unreadable identity store must not become "you are nobody".
            let _ = get_logger_safe().error(
                "Project history read refused: the instance's identities cannot be read",
                meta([("url", path.into()), ("why", why.clone().into())]),
            );
            json_response(
                res,
                503,
                &object([
                    ("error", "Identity state unavailable".into()),
                    (
                        "reason",
                        format!("the reading identity cannot be established right now: {why}. Refusing rather than guessing.").into(),
                    ),
                    ("code", "unavailable:identity-store".into()),
                ]),
            );
            return true;
        }
        ViewerResolution::Viewer { viewer } => viewer,
    };
    if let Some(claimed) = claimed_viewer(&params)
        && viewer.as_deref().map(JsString::from).as_ref() != Some(&claimed)
    {
        let _ = get_logger_safe().warn(
            "Project history read refused: the query string named another identity",
            meta([
                ("url", path.into()),
                ("claimed", claimed.clone().into()),
                (
                    "verified",
                    viewer.as_deref().map_or(Value::Null, Value::from),
                ),
            ]),
        );
        let proved = if viewer.as_deref().is_some_and(|v| !v.is_empty()) {
            "your verified identity"
        } else {
            "an identity this request proved"
        };
        let reason = sb_js::js_concat(&[
            &"this read is scoped to the identity your request PROVES, not to the one it names: \""
                .into(),
            &claimed,
            &format!(
                "\" is not {proved}. Present x-strada-profile-id / x-strada-profile-token, or drop the viewer parameter."
            )
            .into(),
        ]);
        json_response(
            res,
            403,
            &object([
                ("error", "Forbidden".into()),
                ("reason", reason.into()),
                ("code", "deny:claimed-viewer".into()),
            ]),
        );
        return true;
    }

    // Saying so is better than an empty list that looks like "nothing happened".
    let Some(storage) = ctx.daemon_storage.as_ref() else {
        refuse(
            res,
            503,
            "Project history is unavailable (daemon storage not initialized)",
        );
        return true;
    };
    let store = get_project_history_store(storage);

    let failed = |error: String| {
        let _ = get_logger_safe().error(
            "Project history read failed",
            meta([("url", path.into()), ("error", error.into())]),
        );
        refuse(res, 500, "Failed to read the project history");
    };

    if let Some(event_id) = event_id {
        match store.get(&event_id, viewer.as_deref()) {
            Ok(Some(event)) => {
                json_response(res, 200, &object([("event", event.to_value())]));
            }
            // The same answer for "no such event" and "not yours".
            Ok(None) => refuse(
                res,
                404,
                &format!("No project history event {event_id} for this caller"),
            ),
            Err(error) => failed(error.to_string()),
        }
        return true;
    }

    let kinds = match read_kinds(&params) {
        Ok(kinds) => kinds,
        Err(error) => {
            refuse(res, 400, &error);
            return true;
        }
    };
    let project = sb_js::trim(
        params
            .get("project")
            .or_else(|| params.get("projectId"))
            .unwrap_or(""),
    );
    let limit = params.get("limit").map_or(Value::Undefined, Value::from);
    let listed = clamp_limit(&limit)
        .map_err(|e| e.to_string())
        .and_then(|shown| {
            let events = store
                .list(&ReadProjectHistoryQuery {
                    viewer: viewer.clone().filter(|v| !v.is_empty()),
                    project_id: (!project.is_empty()).then(|| project.to_owned()),
                    kinds: (!kinds.is_empty()).then(|| kinds.clone()),
                    limit: Value::Number(shown),
                })
                .map_err(|e| e.to_string())?;
            Ok((shown, events))
        });
    match listed {
        Ok((shown, events)) => json_response(
            res,
            200,
            &object([
                ("viewer", viewer.as_deref().map_or(Value::Null, Value::from)),
                ("limit", Value::Number(shown)),
                ("count", Value::Number(events.len() as f64)),
                (
                    "events",
                    Value::Array(events.iter().map(|event| event.to_value()).collect()),
                ),
            ]),
        ),
        Err(error) => failed(error),
    }
    true
}
