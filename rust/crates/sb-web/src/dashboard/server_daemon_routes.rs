//! `dashboard/server-daemon-routes.ts`: approvals, daemon start and stop, its status, the
//! update check, the webhook and the trigger list.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::daemon::daemon_types::{ITrigger, TriggerState};
use sb_contracts::traits::UpdateControl;
use sb_js::json::{Object, Value};
use sb_js::{DepthGuard, JsString};
use sb_rt::{Thrown, detach};
use sb_security::channels::web::instance_authorization::{
    ViewerResolution, verified_request_identity,
};

use super::json_body::read_json_body;
use super::json_views;
use super::server_types::{
    RouteContext, answer, incoming_headers, object, send_json, send_json_error,
};
use crate::channels::web::transport::http::{Exchange, Response};

const WEBHOOK_BODY_MAX_BYTES: usize = 65_536;

fn failed(error: impl std::fmt::Display) -> AppError {
    AppError::new(error.to_string())
}

/// A throw nothing catches: no answer, and an unhandled rejection.
fn thrown(error: AppError) -> Thrown {
    Thrown(error.message)
}

fn iso(ms: f64) -> Result<String, AppError> {
    sb_js::date::to_iso_string(ms).ok_or_else(|| {
        let mut error = AppError::new("Invalid time value");
        error.name = "RangeError".to_owned();
        error
    })
}

/// Tries to handle a daemon-related route. True when it was handled.
pub fn handle_daemon_routes(
    url: &str,
    method: &str,
    ex: &Exchange,
    ctx: &Rc<RouteContext>,
) -> Result<bool, AppError> {
    let res = &ex.res;
    let post = method == "POST";

    if url.starts_with("/api/daemon/approvals/") && post {
        decide_approval(url, ex, ctx)?;
        return Ok(true);
    }

    if (url == "/api/daemon/start" || url == "/api/daemon/stop") && post {
        let Some(heartbeat) = &ctx.daemon_heartbeat_loop else {
            send_json_error(res, 503, "Daemon not configured. Start with --daemon flag.");
            return Ok(true);
        };
        let start = url == "/api/daemon/start";
        let status = if start && heartbeat.is_running() {
            "already_running"
        } else if start {
            heartbeat.start()?;
            "started"
        } else if !heartbeat.is_running() {
            "already_stopped"
        } else {
            heartbeat.stop()?;
            "stopped"
        };
        send_json(res, &object([("status", status.into())]), 200);
        return Ok(true);
    }

    if url == "/api/daemon" || url.starts_with("/api/daemon?") {
        daemon_status(res, ctx)?;
        return Ok(true);
    }

    if post && url == "/api/update" {
        update_check(res, ctx)?;
        return Ok(true);
    }

    if post && (url == "/api/webhook" || url.starts_with("/api/webhook?")) {
        webhook(ex, ctx);
        return Ok(true);
    }

    if method == "GET" && (url == "/api/triggers" || url.starts_with("/api/triggers?")) {
        let triggers = ctx
            .daemon_registry
            .as_ref()
            .map_or_else(Vec::new, |registry| registry.get_all());
        let mut list = Vec::new();
        for trigger in &triggers {
            let next_run = trigger.get_next_run()?;
            let state = trigger.get_state();
            let metadata = trigger.metadata();
            list.push(object([
                ("id", metadata.name.clone().into()),
                ("name", metadata.name.into()),
                ("type", metadata.r#type.as_str().into()),
                ("state", state.as_str().into()),
                ("enabled", Value::Bool(state != TriggerState::Disabled)),
                (
                    "nextRun",
                    next_run
                        .map(iso)
                        .transpose()?
                        .map_or(Value::Null, Value::from),
                ),
                ("fireCount", 0.0.into()),
            ]));
        }
        send_json(res, &object([("triggers", Value::Array(list))]), 200);
        return Ok(true);
    }

    Ok(false)
}

fn decide_approval(url: &str, ex: &Exchange, ctx: &RouteContext) -> Result<(), AppError> {
    let res = &ex.res;
    let parts = url
        .strip_prefix("/api/daemon/approvals/")
        .and_then(|rest| rest.split_once('/'))
        .filter(|(id, verb)| !id.is_empty() && matches!(*verb, "approve" | "deny"));
    let Some((approval_id, action)) = parts else {
        send_json_error(res, 404, "Not found");
        return Ok(());
    };
    let Some(queue) = &ctx.daemon_approval_queue else {
        send_json_error(res, 503, "Daemon not active");
        return Ok(());
    };
    if queue.get_by_id(approval_id).map_err(failed)?.is_none() {
        send_json_error(res, 404, "Approval not found");
        return Ok(());
    }

    // Who decided, not what it arrived over: the identity the request proves. One that proves
    // none decides unattributed.
    let decided_by = match verified_request_identity(Some(&incoming_headers(&ex.req))) {
        ViewerResolution::Unavailable { why } => {
            let error = format!("Identity state unavailable: {why}");
            send_json_error(res, 503, &error);
            return Ok(());
        }
        ViewerResolution::Viewer { viewer } => viewer,
    };

    let result = if action == "approve" {
        queue.approve(approval_id, decided_by.as_deref())
    } else {
        queue.deny(approval_id, decided_by.as_deref())
    };
    match result {
        // A decision that did not land (expired, already decided) is refused with the
        // actual status.
        Ok(result) if !result.applied => {
            let error = format!(
                "Approval is {}, not pending — {action} not applied",
                result.status_text()
            );
            send_json_error(res, 409, &error);
        }
        Ok(result) => send_json(res, &object([("status", result.status_text().into())]), 200),
        Err(_) => send_json_error(res, 400, &format!("Failed to {action} approval")),
    }
    Ok(())
}

fn daemon_status(res: &Response, ctx: &RouteContext) -> Result<(), AppError> {
    let identity = || {
        ctx.identity_manager
            .as_ref()
            .map_or(Value::Null, |manager| {
                json_views::identity(&manager.borrow().get_state())
            })
    };
    let manifest = ctx
        .capability_manifest
        .clone()
        .map_or(Value::Null, Value::from);
    let boot_report = ctx
        .boot_report
        .as_ref()
        .map_or(Value::Null, json_views::boot_report);
    let notices = Value::Array(
        ctx.startup_notices
            .iter()
            .map(|n| Value::from(n.clone()))
            .collect(),
    );

    // No daemon running: the identity is still answered when there is one.
    let Some(heartbeat) = &ctx.daemon_heartbeat_loop else {
        let budget = object([
            ("usedUsd", 0.0.into()),
            ("limitUsd", 0.0.into()),
            ("pct", 0.0.into()),
        ]);
        send_json(
            res,
            &object([
                ("running", Value::Bool(false)),
                ("configured", Value::Bool(false)),
                ("triggers", Value::Array(Vec::new())),
                ("budget", budget),
                ("approvalQueue", Value::Array(Vec::new())),
                ("identity", identity()),
                ("capabilityManifest", manifest),
                ("bootReport", boot_report),
                ("triggerHistory", Value::Array(Vec::new())),
                ("startupNotices", notices),
            ]),
            200,
        );
        return Ok(());
    };

    let status = heartbeat.get_daemon_status()?;
    let triggers = ctx
        .daemon_registry
        .as_ref()
        .map_or_else(Vec::new, |registry| registry.get_all());
    let pending = match &ctx.daemon_approval_queue {
        Some(queue) => queue.get_pending().map_err(failed)?,
        None => Vec::new(),
    };

    let mut trigger_list = Vec::new();
    for trigger in &triggers {
        let breaker = heartbeat.get_circuit_breaker(&trigger.metadata().name);
        let next_run = trigger.get_next_run()?;
        let metadata = trigger.metadata();
        trigger_list.push(object([
            ("name", metadata.name.into()),
            ("type", metadata.r#type.as_str().into()),
            ("state", trigger.get_state().as_str().into()),
            (
                "circuitState",
                breaker.map_or("CLOSED", |b| b.get_state().as_str()).into(),
            ),
            ("lastFired", Value::Null),
            (
                "nextRun",
                next_run
                    .map(iso)
                    .transpose()?
                    .map_or(Value::Null, Value::from),
            ),
        ]));
    }

    let identity = identity();
    let history = build_trigger_history(&triggers, ctx);

    let queue = pending.iter().map(|entry| {
        let mut out = Object::new();
        out.insert("id", entry.id.clone());
        out.insert("toolName", entry.tool_name.clone());
        if let Some(name) = &entry.trigger_name {
            out.insert("triggerName", name.clone());
        }
        out.insert("status", entry.status.as_str());
        out.insert("createdAt", entry.created_at);
        out.insert("expiresAt", entry.expires_at);
        Value::Object(out)
    });
    let usage = &status.budget_usage;
    send_json(
        res,
        &object([
            ("running", Value::Bool(status.running)),
            ("configured", Value::Bool(true)),
            ("intervalMs", status.interval_ms.into()),
            ("triggers", Value::Array(trigger_list)),
            (
                "budget",
                object([
                    ("usedUsd", usage.used_usd.into()),
                    ("limitUsd", usage.limit_usd.unwrap_or(0.0).into()),
                    ("pct", usage.pct.into()),
                ]),
            ),
            ("approvalQueue", Value::Array(queue.collect())),
            ("identity", identity),
            ("capabilityManifest", manifest),
            ("bootReport", boot_report),
            ("triggerHistory", history),
            ("startupNotices", notices),
        ]),
        200,
    );
    Ok(())
}

fn update_check(res: &Response, ctx: &RouteContext) -> Result<(), AppError> {
    let Some(updater) = ctx.auto_updater.clone() else {
        send_json_error(res, 503, "Auto-updater not available");
        return Ok(());
    };
    let now = super::clock::now();
    let since = now - ctx.last_update_check_ms.get();
    if since < 60_000.0 {
        let retry_after = ((60_000.0 - since) / 1000.0).ceil();
        let text = sb_js::number::number_to_string(retry_after);
        answer(
            res,
            429,
            &[("Content-Type", "application/json"), ("Retry-After", &text)],
            &object([
                (
                    "error",
                    "Rate limit: update check allowed once per 60 seconds".into(),
                ),
                ("retryAfterSeconds", retry_after.into()),
            ]),
        )
        .map_err(failed)?;
        return Ok(());
    }
    ctx.last_update_check_ms.set(now);
    check_now(updater, res.clone());
    Ok(())
}

fn check_now(updater: Rc<dyn UpdateControl>, res: Response) {
    detach("update check", async move {
        let result = match updater.request_immediate_check().await {
            Ok(result) => result,
            Err(error) => {
                send_json_error(&res, 500, &error.message);
                return Ok(());
            }
        };
        let current = Value::from(result.current_version);
        let latest = result.latest_version.unwrap_or(Value::Null);
        if let Some(error) = result.error.filter(|e| !e.is_empty()) {
            let body = object([
                ("status", "check_failed".into()),
                ("currentVersion", current),
                ("latestVersion", latest),
                ("error", error.into()),
            ]);
            send_json(&res, &body, 502);
            return Ok(());
        }
        let held_back = result.held_back.filter(|h| !h.is_empty());
        // "update_pending" for an update a failed one holds back was a promise nothing
        // would keep.
        let status = if held_back.is_some() {
            "held_back"
        } else if result.available {
            "update_pending"
        } else {
            "up_to_date"
        };
        let mut body = Object::new();
        body.insert("status", status);
        body.insert("currentVersion", current);
        body.insert("latestVersion", latest);
        if let Some(detail) = held_back {
            body.insert("detail", detail);
        }
        send_json(&res, &Value::Object(body), 200);
        Ok(())
    });
}

/// JavaScript's truthiness.
pub(crate) fn truthy(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// `${value}`. An object whose `toString` is not a function throws.
pub(crate) fn template(value: &Value) -> Result<JsString, AppError> {
    if let Some(text) = value.as_str() {
        return Ok(text.clone());
    }
    let text = sb_js::template_string(value, &mut DepthGuard::new(3000));
    text.map(JsString::from).map_err(|thrown| {
        let mut error = AppError::new(thrown.message);
        error.name = format!("{:?}", thrown.kind);
        error
    })
}

fn webhook(ex: &Exchange, ctx: &Rc<RouteContext>) {
    let res = &ex.res;
    // Auth by the headers alone, no body needed.
    let auth = sb_daemon::daemon::triggers::webhook_trigger::validate_webhook_auth(
        ex.req.header("x-webhook-secret").as_deref(),
        ex.req.header("authorization").as_deref(),
        ctx.webhook_secret.as_deref(),
        ctx.dashboard_token.as_deref(),
    );
    if !auth.valid {
        send_json_error(
            res,
            auth.status.unwrap_or(401),
            auth.message.unwrap_or("Unauthorized"),
        );
        return;
    }

    let source_ip = ex.req.remote_address.as_deref().unwrap_or("unknown");
    let now = super::clock::now();
    if let Some(limiter) = &ctx.webhook_rate_limiter {
        limiter.cleanup(now);
        if !limiter.is_allowed(now, source_ip) {
            send_json_error(res, 429, "Rate limit exceeded");
            return;
        }
    }

    let (ex, ctx) = (ex.clone(), ctx.clone());
    detach("webhook", async move {
        let res = &ex.res;
        let Some(parsed) = read_json_body(&ex.body, res, WEBHOOK_BODY_MAX_BYTES).await else {
            return Ok(());
        };
        if !truthy(&parsed) {
            return Ok(());
        }
        let field = |name: &str| match &parsed {
            Value::Object(body) => body.get(name).filter(|v| truthy(v)),
            _ => None,
        };
        let Some(action) = field("action") else {
            send_json_error(res, 400, "Missing required field: action");
            return Ok(());
        };
        let triggers = ctx.webhook_triggers.as_deref().unwrap_or_default();
        if triggers.is_empty() {
            send_json_error(res, 503, "No webhook triggers registered");
            return Ok(());
        }
        let target = match field("trigger") {
            Some(wanted) => {
                let found = triggers
                    .iter()
                    .find(|(name, _)| wanted.as_str() == Some(&JsString::from(name.as_str())));
                let Some(found) = found else {
                    let mut error = JsString::from("Webhook trigger '");
                    error.push(&template(wanted).map_err(thrown)?);
                    error.push_str("' not found");
                    send_json(res, &object([("error", error.into())]), 404);
                    return Ok(());
                };
                Some(found)
            }
            None => triggers.first(),
        };
        let Some((_, target)) = target else {
            send_json_error(res, 503, "No webhook triggers available");
            return Ok(());
        };
        let source = ex.req.header("x-webhook-source").map(JsString::from);
        // The trigger keeps the context and reads nothing of it.
        let context = match field("context") {
            Some(Value::Object(context)) => Some(context.clone()),
            _ => None,
        };
        target.push_event(template(action).map_err(thrown)?, source, context);
        let body = object([
            ("status", "accepted".into()),
            ("triggerId", target.metadata().name.into()),
        ]);
        send_json(res, &body, 200);
        Ok(())
    });
}

/// The fire history of each registered trigger, from the daemon's storage.
pub(crate) fn build_trigger_history(triggers: &[Rc<dyn ITrigger>], ctx: &RouteContext) -> Value {
    let history = triggers.iter().map(|trigger| {
        let metadata = trigger.metadata();
        let fires = ctx.daemon_storage.as_ref().and_then(|storage| {
            let history = storage
                .get_trigger_fire_history(&metadata.name, ctx.history_depth)
                .ok()?;
            history
                .into_iter()
                .map(|fire| {
                    Some(object([
                        ("timestamp", iso(fire.timestamp).ok()?.into()),
                        ("result", fire.result.as_str().into()),
                        (
                            "durationMs",
                            fire.duration_ms.map_or(Value::Null, Value::from),
                        ),
                    ]))
                })
                .collect::<Option<Vec<_>>>()
        });
        object([
            ("triggerName", metadata.name.into()),
            ("type", metadata.r#type.as_str().into()),
            ("fires", Value::Array(fires.unwrap_or_default())),
        ])
    });
    Value::Array(history.collect())
}
