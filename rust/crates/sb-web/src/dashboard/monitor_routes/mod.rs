//! `dashboard/monitor-routes.ts`: `/api/monitor/*`. The gate decisions are here; the reads and
//! the markdown export (owner list W10-08) are in [`reads`].

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::{GateAction, MonitorGateResponse, WorkspaceEvent};
use sb_goals::goals::goal_storage::GoalStorage;
use sb_js::json::{self, Value};
use sb_log::{Meta, get_logger_safe};
use sb_rt::start;
use sb_security::channels::web::instance_access::{InstanceResource, InstanceSurface};
use sb_security::channels::web::instance_authorization::{
    InstanceAuthorization, authorize_instance_request,
};

use super::json_body::read_json_body;
use super::route_segment::safe_decode_segment;
use super::server_types::{incoming_headers, object, send_json};
use crate::channels::web::transport::http::{Exchange, Response};

pub mod reads;

pub use reads::{MonitorActivityEntry, MonitorActivityLog};

const MAX_GATE_BODY_BYTES: usize = 4096;

/// A task as these routes read it.
#[derive(Clone, Debug, PartialEq)]
pub struct MonitorTaskRecord {
    pub id: String,
    pub chat_id: String,
    pub channel_type: String,
    /// The identity the task was submitted for; for the web channel, its profileId.
    pub user_id: Option<String>,
    pub title: sb_js::JsString,
    pub status: String,
    pub created_at: f64,
    pub updated_at: f64,
    pub completed_at: Option<f64>,
    pub result: Option<sb_js::JsString>,
    pub error: Option<sb_js::JsString>,
}

/// What these routes take from the task manager.
pub trait MonitorTaskManager {
    fn list_all_active_tasks(&self) -> Result<Vec<MonitorTaskRecord>, AppError>;
    /// `listRecoverableTasks?.(limit)`: nothing where the manager has no such method.
    fn list_recoverable_tasks(&self, limit: f64) -> Result<Vec<MonitorTaskRecord>, AppError> {
        let _ = limit;
        Ok(Vec::new())
    }
}

/// The active tasks the monitor shows: once each, without the daemon's, newest first.
fn active_standalone_tasks(
    task_manager: Option<&Rc<dyn MonitorTaskManager>>,
) -> Result<Vec<MonitorTaskRecord>, AppError> {
    let Some(manager) = task_manager else {
        return Ok(Vec::new());
    };
    let mut all = manager.list_all_active_tasks()?;
    all.extend(manager.list_recoverable_tasks(20.0)?);
    let mut seen = std::collections::HashSet::new();
    all.retain(|task| seen.insert(task.id.clone()));
    all.retain(|task| task.channel_type != "daemon");
    all.sort_by(|left, right| {
        right
            .updated_at
            .partial_cmp(&left.updated_at)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(all)
}

fn json_response(res: &Response, status: u16, body: &Value) {
    send_json(res, body, status);
}

fn log_meta(entries: &[(&str, &str)]) -> Option<Meta> {
    Some(
        entries
            .iter()
            .map(|(key, value)| (*key, Value::from(*value)))
            .collect(),
    )
}

/// Whose gate decision is this? A task's owner is asked of the shared-instance model; an id
/// whose owner cannot be established is not a grant. `false` when the request was answered.
fn allow_gate_decision(
    exchange: &Exchange,
    task_manager: Option<&Rc<dyn MonitorTaskManager>>,
    task_id: &str,
    what: &str,
) -> Result<bool, AppError> {
    let tasks = active_standalone_tasks(task_manager)?;
    let owner = tasks
        .iter()
        .find(|candidate| candidate.id == task_id)
        .and_then(|task| task.user_id.as_deref())
        .map(sb_js::trim)
        .filter(|owner| !owner.is_empty());
    let resource = InstanceResource {
        profile_id: owner.map(str::to_owned),
        chat_id: None,
    };
    let headers = incoming_headers(&exchange.req);
    let verdict = authorize_instance_request(
        Some(&headers),
        InstanceSurface::TaskControl,
        what,
        Some(&resource),
    );
    let decision = match verdict {
        InstanceAuthorization::Unavailable { why } => {
            let _ = get_logger_safe().error(
                "Monitor gate decision refused: the instance's identities cannot be read",
                log_meta(&[("what", what), ("why", &why)]),
            );
            json_response(
                &exchange.res,
                503,
                &object([
                    ("error", "Identity state unavailable".into()),
                    (
                        "reason",
                        format!("whose task this is cannot be established right now: {why}. Refusing rather than guessing.").into(),
                    ),
                    ("code", "unavailable:identity-store".into()),
                ]),
            );
            return Ok(false);
        }
        InstanceAuthorization::Decision(decision) => decision,
    };
    if decision.allowed {
        return Ok(true);
    }
    let _ = get_logger_safe().warn(
        "Monitor gate decision refused by the shared-instance model",
        log_meta(&[
            ("what", what),
            ("code", decision.code.as_str()),
            ("reason", &decision.reason),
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
    Ok(false)
}

/// `/^\/api\/monitor\/task\/([^/?]+)<suffix>$/`.
fn task_segment<'a>(url: &'a str, suffix: &str) -> Option<&'a str> {
    url.strip_prefix("/api/monitor/task/")?
        .strip_suffix(suffix)
        .filter(|segment| !segment.is_empty() && !segment.contains(['/', '?']))
}

/// The task id of a segment, or the 400 that answers it.
fn task_id_of(segment: &str, res: &Response) -> Option<String> {
    let id = safe_decode_segment(segment).filter(|id| sb_js::len16(id) <= 128);
    if id.is_none() {
        json_response(res, 400, &object([("error", "Invalid task id".into())]));
    }
    id
}

/// The body's `rootId ?? ''`: its text, and the value itself when the text
/// does not carry it.
fn gate_root_id(parsed: &Value) -> (String, Option<Value>) {
    let sent = match parsed.get("rootId") {
        None | Some(Value::Null | Value::Undefined) => return (String::new(), None),
        Some(sent) => sent,
    };
    let text = match sent {
        Value::String(root) => root.to_string_lossy(),
        other => json::stringify(other).unwrap_or_default(),
    };
    let carried = Value::from(text.as_str()) == *sent;
    (text, (!carried).then(|| sent.clone()))
}

#[allow(clippy::too_many_arguments)]
fn gate_decision(
    exchange: &Exchange,
    task_manager: Option<&Rc<dyn MonitorTaskManager>>,
    workspace_bus: Option<&WorkspaceBus>,
    segment: &str,
    action: GateAction,
    done: &'static str,
) -> Result<(), AppError> {
    let res = &exchange.res;
    let Some(task_id) = task_id_of(segment, res) else {
        return Ok(());
    };
    let verb = action.as_str();
    let what = format!("POST /api/monitor/task/{task_id}/{verb}");
    if !allow_gate_decision(exchange, task_manager, &task_id, &what)? {
        return Ok(());
    }
    let Some(bus) = workspace_bus.cloned() else {
        json_response(
            res,
            503,
            &object([("error", "Workspace bus not available".into())]),
        );
        return Ok(());
    };
    let (body, res) = (exchange.body.clone(), res.clone());
    drop(start(async move {
        let Some(parsed) = read_json_body(&body, &res, MAX_GATE_BODY_BYTES).await else {
            return;
        };
        if !json::truthy(&parsed) {
            return;
        }
        // Measure the consumer, not the emit.
        if bus.listener_count("monitor:gate_response") == 0 {
            json_response(
                &res,
                503,
                &object([
                    (
                        "error",
                        format!("No gate consumer attached — {verb} not applied").into(),
                    ),
                    ("taskId", task_id.into()),
                ]),
            );
            return;
        }
        let (root_id, root_id_sent) = gate_root_id(&parsed);
        bus.emit(&WorkspaceEvent::MonitorGateResponse(MonitorGateResponse {
            node_id: task_id.clone(),
            root_id,
            root_id_sent,
            action,
            source: "dashboard".to_owned(),
            timestamp: sb_rt::date_now(),
        }));
        json_response(
            &res,
            200,
            &object([("status", done.into()), ("taskId", task_id.into())]),
        );
    }));
    Ok(())
}

/// Handle `/api/monitor/*`. `false` when the request is not this module's; an `Err` is what
/// the original throws out of the handler.
#[allow(clippy::too_many_arguments)]
pub fn handle_monitor_route(
    url: &str,
    method: &str,
    exchange: &Exchange,
    goal_storage: Option<&Rc<GoalStorage>>,
    task_manager: Option<&Rc<dyn MonitorTaskManager>>,
    workspace_bus: Option<&WorkspaceBus>,
    activity_log: &MonitorActivityLog,
) -> Result<bool, AppError> {
    if !url.starts_with("/api/monitor") {
        return Ok(false);
    }
    if reads::handle(
        url,
        method,
        exchange,
        goal_storage,
        task_manager,
        activity_log,
    ) {
        return Ok(true);
    }
    if method == "POST" {
        if let Some(segment) = task_segment(url, "/approve") {
            gate_decision(
                exchange,
                task_manager,
                workspace_bus,
                segment,
                GateAction::Approve,
                "approved",
            )?;
            return Ok(true);
        }
        if let Some(segment) = task_segment(url, "/skip") {
            gate_decision(
                exchange,
                task_manager,
                workspace_bus,
                segment,
                GateAction::Skip,
                "skipped",
            )?;
            return Ok(true);
        }
    }
    // No match within /api/monitor.
    json_response(
        &exchange.res,
        404,
        &object([("error", "Monitor endpoint not found".into())]),
    );
    Ok(true)
}
