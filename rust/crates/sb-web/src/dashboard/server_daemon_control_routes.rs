//! `dashboard/server-daemon-control-routes.ts`: the routes `strada daemon …` uses from a
//! shell. They act on the runtime's [`DaemonContext`], as the in-process commands do.

use std::future::Future;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::config::subsystem_config_types::{ModelTier, UrgencyLevel};
use sb_contracts::daemon::reporting::notification_types::NotificationPayload;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::zod::{Schema, boolean, enumeration, number, strict_object, string};
use sb_rt::detach;

use super::daemon_jobs::{DaemonJobStart, JobRun};
use super::json_body::read_json_body;
use super::json_views;
use super::server_types::{RouteContext, object, search_params, send_json, send_json_error};
use crate::channels::web::transport::http::{Exchange, Response};
use crate::daemon::daemon_cli::DaemonContext;
use sb_daemon::daemon::heartbeat_loop::TriggerFireOutcome;

/// The default `maxBytes` of the server's `readJsonBody`.
pub(crate) const COMMAND_BODY_MAX_BYTES: usize = 4096;

fn is_uuid(id: &str, hex: impl Fn(u8) -> bool) -> bool {
    let bytes = id.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(at, b)| match at {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => hex(*b),
        })
}

/// `AGENT_ACTION_RE`: the agent's id and "stop", "start" or "budget".
fn agent_action(url: &str) -> Option<(&str, &str)> {
    let (id, action) = url.strip_prefix("/api/agents/")?.split_once('/')?;
    (is_uuid(id, |b| b.is_ascii_hexdigit()) && matches!(action, "stop" | "start" | "budget"))
        .then_some((id, action))
}

/// `^\/api\/daemon\/approvals\/[^/]+\/(approve|deny)$`.
fn is_approval_decision(url: &str) -> bool {
    url.strip_prefix("/api/daemon/approvals/")
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(id, verb)| !id.is_empty() && matches!(verb, "approve" | "deny"))
}

/// True when `method url` is one of `LOCAL_OPERATOR_ROUTES`: the only requests the local
/// operator credential is accepted on. The URL is matched whole.
pub fn is_local_operator_route(method: &str, url: &str) -> bool {
    method == "POST"
        && (matches!(
            url,
            "/api/daemon/trigger"
                | "/api/daemon/circuit/reset"
                | "/api/daemon/budget/reset"
                | "/api/daemon/digest/send"
                | "/api/daemon/notify"
                | "/api/delegations/tier"
                | "/api/consolidation/run"
                | "/api/consolidation/undo"
                | "/api/deployment/check"
        ) || agent_action(url).is_some()
            || is_approval_decision(url))
}

pub const URGENCY_LEVELS: [&str; 5] = ["silent", "low", "medium", "high", "critical"];
pub const DELEGATION_TIERS: [&str; 4] = ["local", "cheap", "standard", "premium"];

fn no_arguments() -> Schema {
    strict_object::<&str>([])
}

fn trigger_body() -> Schema {
    strict_object([("name", string().min(1.0).max(200.0))])
}

/// A test notification: short enough to fit the reader's 4 KiB bound as JSON.
fn notify_body() -> Schema {
    strict_object([
        ("level", enumeration(URGENCY_LEVELS)),
        ("message", string().min(1.0).max(1000.0)),
    ])
}

fn agent_stop_body() -> Schema {
    strict_object([("force", boolean().optional())])
}

fn agent_budget_body() -> Schema {
    strict_object([("usd", number().positive())])
}

fn tier_body() -> Schema {
    strict_object([
        ("type", string().min(1.0).max(100.0)),
        ("tier", enumeration(DELEGATION_TIERS)),
    ])
}

fn undo_body() -> Schema {
    strict_object([("logId", string().min(1.0).max(200.0))])
}

pub(crate) fn deployment_check_body() -> Schema {
    strict_object([("propose", boolean().optional())])
}

fn is_json_content_type(header: Option<&str>) -> bool {
    header.is_some_and(|value| {
        let essence = value.split(';').next().unwrap_or_default();
        sb_js::to_lower_case(sb_js::trim(essence)) == "application/json"
    })
}

/// The body of a mutation: declared JSON, read through the bounded reader, and validated
/// whole. Answers the error itself and gives `None` when it is not usable.
pub(crate) async fn read_command_body(ex: &Exchange, schema: &Schema) -> Option<Value> {
    if !is_json_content_type(ex.req.header("content-type").as_deref()) {
        send_json_error(&ex.res, 415, "Content-Type must be application/json");
        return None;
    }
    let raw = read_json_body(&ex.body, &ex.res, COMMAND_BODY_MAX_BYTES).await;
    let Some(raw) = raw.filter(|raw| *raw != Value::Null) else {
        // The reader answered its own errors; a literal `null` body it did not.
        if !ex.res.headers_sent() {
            send_json_error(&ex.res, 400, "body: expected a JSON object");
        }
        return None;
    };
    match schema.safe_parse(raw) {
        Ok(data) => Some(data),
        Err(issues) => {
            let error = match issues.message_of(0) {
                Some(message) => {
                    let path = issues.path_of(0);
                    let mut line = if path.is_empty() {
                        JsString::from("body")
                    } else {
                        path
                    };
                    line.push_str(": ");
                    line.push(message);
                    line
                }
                None => JsString::from("Invalid request body"),
            };
            send_json(&ex.res, &object([("error", Value::from(error))]), 400);
            None
        }
    }
}

const DAEMON_OFF: &str =
    "Daemon mode is not enabled in the running Strada (start it with --daemon)";

/// The daemon's context, or a 503 naming why there is none.
fn daemon_or_503(ctx: &RouteContext, res: &Response) -> Option<Rc<DaemonContext>> {
    if ctx.daemon_cli_context.is_none() {
        send_json_error(res, 503, DAEMON_OFF);
    }
    ctx.daemon_cli_context.clone()
}

fn query_limit(url: &str, fallback: f64) -> f64 {
    let parsed = search_params(url)
        .get("limit")
        .map_or(f64::NAN, |raw| sb_js::number::parse_int(raw, 10));
    if parsed.is_finite() && parsed > 0.0 {
        parsed.min(1000.0)
    } else {
        fallback
    }
}

/// Runs `respond` for a validated body, or answers 500 with what it threw.
pub(crate) fn with_body<F, Fut>(ex: &Exchange, schema: Schema, respond: F)
where
    F: FnOnce(Object) -> Fut + 'static,
    Fut: Future<Output = Result<(), AppError>> + 'static,
{
    let ex = ex.clone();
    detach("daemon command", async move {
        // Every schema here is an object's: what parses is an object.
        if let Some(Value::Object(ref body)) = read_command_body(&ex, &schema).await
            && let Err(error) = respond(body.clone()).await
            && !ex.res.headers_sent()
        {
            send_json_error(&ex.res, 500, &error.message);
        }
        Ok(())
    });
}

/// A member the schema has made a string.
fn member(body: &Object, name: &str) -> JsString {
    body.get(name)
        .and_then(Value::as_str)
        .cloned()
        .unwrap_or_default()
}

/// Starts `run` as the one `kind` job: 202 `{ jobId }` at once, or 409 naming the job of
/// that kind still running.
pub(crate) fn start_daemon_job(
    res: &Response,
    ctx: &RouteContext,
    kind: &'static str,
    run: impl FnOnce() -> JobRun,
) {
    match ctx.daemon_jobs.start(kind, run) {
        DaemonJobStart::Busy(running) => {
            let error = format!("A {kind} job is already running: {}", running.id);
            send_json(
                res,
                &object([("error", error.into()), ("jobId", running.id.into())]),
                409,
            );
        }
        DaemonJobStart::Started(job) => send_json(
            res,
            &object([
                ("jobId", job.id.into()),
                ("kind", kind.into()),
                ("state", job.state.into()),
                ("startedAt", job.started_at.into()),
            ]),
            202,
        ),
    }
}

/// Tries to handle a daemon control route. True when it was handled.
pub fn handle_daemon_control_routes(
    url: &str,
    method: &str,
    ex: &Exchange,
    ctx: &Rc<RouteContext>,
) -> Result<bool, AppError> {
    Ok(handle_daemon_reads(url, method, ex, ctx)?
        || handle_daemon_changes(url, method, ex, ctx)
        || handle_agent_changes(url, method, ex, ctx)
        || handle_memory_and_delegation_changes(url, method, ex, ctx))
}

fn handle_daemon_reads(
    url: &str,
    method: &str,
    ex: &Exchange,
    ctx: &Rc<RouteContext>,
) -> Result<bool, AppError> {
    if method != "GET" {
        return Ok(false);
    }
    let res = &ex.res;
    let path = url.split('?').next().unwrap_or(url);
    let daemon = ctx.daemon_cli_context.as_ref();
    let off = |unavailable: &str| {
        let reason = if daemon.is_some() {
            unavailable
        } else {
            DAEMON_OFF
        };
        send_json(
            res,
            &object([("enabled", Value::Bool(false)), ("reason", reason.into())]),
            200,
        );
    };
    let enabled = |name: &str, value: Value| {
        send_json(
            res,
            &object([("enabled", Value::Bool(true)), (name, value)]),
            200,
        );
    };

    match path {
        "/api/daemon/audit" => {
            let Some(daemon) = daemon else {
                off(DAEMON_OFF);
                return Ok(true);
            };
            let entries = daemon
                .approval_queue
                .get_audit_log(Some(query_limit(url, 20.0)))
                .map_err(|error| AppError::new(error.to_string()))?;
            enabled(
                "entries",
                Value::Array(entries.iter().map(json_views::audit).collect()),
            );
        }
        "/api/daemon/notifications" => {
            let Some(router) = daemon.and_then(|d| d.notification_router.clone()) else {
                off("The notification router is not available in the running Strada");
                return Ok(true);
            };
            let level = search_params(url).get("level").map(UrgencyLevel::parse);
            if level == Some(None) {
                let allowed = URGENCY_LEVELS.join(", ");
                send_json_error(res, 400, &format!("level must be one of: {allowed}"));
                return Ok(true);
            }
            let entries = router.get_history(query_limit(url, 20.0), level.flatten())?;
            enabled(
                "entries",
                Value::Array(entries.iter().map(json_views::notification).collect()),
            );
        }
        "/api/daemon/digest/preview" => {
            let Some(reporter) = daemon.and_then(|d| d.digest_reporter.clone()) else {
                off("The digest reporter is not available in the running Strada");
                return Ok(true);
            };
            enabled("markdown", reporter.preview_digest()?.into());
        }
        "/api/consolidation/preview" => {
            let Some(engine) = daemon.and_then(|d| d.consolidation_engine.clone()) else {
                send_json(res, &object([("enabled", Value::Bool(false))]), 200);
                return Ok(true);
            };
            let pending = sb_rt::start(engine.preview());
            let res = res.clone();
            detach("consolidation preview", async move {
                match pending.await {
                    Ok(preview) => {
                        let mut out = Object::new();
                        out.insert("enabled", Value::Bool(true));
                        for (name, value) in preview.iter() {
                            out.insert(name.clone(), value.clone());
                        }
                        send_json(&res, &Value::Object(out), 200);
                    }
                    Err(error) => send_json_error(&res, 500, &error.message),
                }
                Ok(())
            });
        }
        _ if path.starts_with("/api/daemon/jobs/") => {
            let job = path
                .strip_prefix("/api/daemon/jobs/")
                .filter(|id| is_uuid(id, |b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
                .and_then(|id| ctx.daemon_jobs.get(id));
            match job {
                Some(job) => send_json(res, &job.to_value(), 200),
                None => send_json_error(
                    res,
                    404,
                    "No such job: this run of Strada never started it, or it finished more than an hour ago",
                ),
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// `{ trigger: name, ...outcome }`, and the error when it did not fire.
fn fire_answer(name: &JsString, outcome: &TriggerFireOutcome) -> (Object, u16) {
    let mut out = Object::new();
    out.insert("trigger", name.clone());
    let failure = |middle: &str, tail: &str| {
        let mut line = JsString::from("Trigger '");
        line.push(name);
        line.push_str(middle);
        line.push_str(tail);
        line
    };
    let status = match outcome {
        TriggerFireOutcome::Submitted { task_id } => {
            out.insert("status", "submitted");
            out.insert("taskId", task_id.clone());
            200
        }
        TriggerFireOutcome::Approval => {
            out.insert("status", "approval");
            200
        }
        TriggerFireOutcome::Refused { gate, reason } => {
            out.insert("status", "refused");
            out.insert("gate", gate.as_str());
            out.insert("reason", reason.clone());
            out.insert("error", failure("' did not fire: ", reason));
            409
        }
        TriggerFireOutcome::NotFound => {
            out.insert("status", "not_found");
            out.insert("error", failure("' not found", ""));
            404
        }
    };
    (out, status)
}

fn handle_daemon_changes(url: &str, method: &str, ex: &Exchange, ctx: &Rc<RouteContext>) -> bool {
    if method != "POST" {
        return false;
    }
    let res = ex.res.clone();
    match url {
        "/api/daemon/trigger" => {
            let Some(daemon) = daemon_or_503(ctx, &res) else {
                return true;
            };
            with_body(ex, trigger_body(), move |body| async move {
                // The path a scheduled fire takes, every gate included.
                let name = member(&body, "name");
                let outcome = daemon.heartbeat_loop.fire_now(&name)?;
                let (answer, status) = fire_answer(&name, &outcome);
                send_json(&res, &Value::Object(answer), status);
                Ok(())
            });
        }
        "/api/daemon/circuit/reset" => {
            let Some(daemon) = daemon_or_503(ctx, &res) else {
                return true;
            };
            with_body(ex, trigger_body(), move |body| async move {
                let name = member(&body, "name");
                let Some(breaker) = daemon.heartbeat_loop.get_circuit_breaker(&name) else {
                    let mut error = JsString::from("No circuit breaker found for trigger '");
                    error.push(&name);
                    error.push_str("'");
                    send_json(&res, &object([("error", error.into())]), 404);
                    return Ok(());
                };
                breaker.reset();
                let key = name.to_string_lossy();
                let snap = breaker.serialize();
                daemon
                    .storage
                    .upsert_circuit_state(
                        &key,
                        snap.state,
                        snap.consecutive_failures,
                        Some(snap.last_failure_time),
                        snap.cooldown_ms,
                    )
                    .map_err(|error| AppError::new(error.to_string()))?;
                send_json(
                    &res,
                    &object([
                        ("status", "reset".into()),
                        ("trigger", name.into()),
                        ("state", breaker.get_state().as_str().into()),
                    ]),
                    200,
                );
                Ok(())
            });
        }
        "/api/daemon/budget/reset" => {
            let Some(daemon) = daemon_or_503(ctx, &res) else {
                return true;
            };
            with_body(ex, no_arguments(), move |_| async move {
                daemon.budget_tracker.reset_budget()?;
                send_json(&res, &object([("status", "reset".into())]), 200);
                Ok(())
            });
        }
        "/api/daemon/digest/send" => {
            let Some(daemon) = daemon_or_503(ctx, &res) else {
                return true;
            };
            let Some(reporter) = daemon.digest_reporter.clone() else {
                send_json_error(
                    &res,
                    503,
                    "The digest reporter is not available in the running Strada",
                );
                return true;
            };
            with_body(ex, no_arguments(), move |_| async move {
                let delivery = reporter.send_digest().await?;
                let mut out = Object::new();
                if delivery.delivered {
                    out.insert("status", "sent");
                } else {
                    out.insert("status", "not_delivered");
                    if let Some(reason) = delivery.reason {
                        out.insert("reason", reason);
                    }
                }
                send_json(&res, &Value::Object(out), 200);
                Ok(())
            });
        }
        "/api/daemon/notify" => {
            let Some(daemon) = daemon_or_503(ctx, &res) else {
                return true;
            };
            let Some(router) = daemon.notification_router.clone() else {
                send_json_error(
                    &res,
                    503,
                    "The notification router is not available in the running Strada",
                );
                return true;
            };
            with_body(ex, notify_body(), move |body| async move {
                let level = member(&body, "level").to_string_lossy();
                // The schema has let only these five through.
                let level = UrgencyLevel::parse(&level).unwrap_or(UrgencyLevel::Silent);
                let outcome = router
                    .notify(NotificationPayload {
                        level,
                        title: JsString::from("Manual test"),
                        message: member(&body, "message"),
                        action_hint: None,
                        source_event: None,
                        timestamp: super::clock::now(),
                        chat_id: None,
                        channel_type: None,
                    })
                    .await?;
                let mut out = Object::new();
                let sent = !outcome.delivered_to.is_empty();
                out.insert("status", if sent { "sent" } else { "not_delivered" });
                out.insert("level", level.as_str());
                json_views::outcome(&mut out, &outcome);
                send_json(&res, &Value::Object(out), 200);
                Ok(())
            });
        }
        _ => return false,
    }
    true
}

fn handle_agent_changes(url: &str, method: &str, ex: &Exchange, ctx: &Rc<RouteContext>) -> bool {
    let Some((id, action)) = agent_action(url).filter(|_| method == "POST") else {
        return false;
    };
    let id = id.to_owned();
    let res = ex.res.clone();
    let Some(daemon) = daemon_or_503(ctx, &res) else {
        return true;
    };
    let Some(manager) = daemon.agent_manager.clone() else {
        send_json_error(
            &res,
            503,
            "Multi-agent mode is not enabled in the running Strada",
        );
        return true;
    };
    let conflict = |res: &Response, verb: &str, error: &AppError| {
        send_json_error(
            res,
            409,
            &format!("Failed to {verb} agent: {}", error.message),
        );
    };
    match action {
        "stop" => with_body(ex, agent_stop_body(), move |body| async move {
            let force = body.get("force") == Some(&Value::Bool(true));
            if let Err(error) = manager.stop_agent(id, force).await {
                conflict(&res, "stop", &error);
                return Ok(());
            }
            let answer = [("status", "stopped".into()), ("force", Value::Bool(force))];
            send_json(&res, &object(answer), 200);
            Ok(())
        }),
        "start" => with_body(ex, no_arguments(), move |_| async move {
            if let Err(error) = manager.start_agent(id).await {
                conflict(&res, "start", &error);
                return Ok(());
            }
            send_json(&res, &object([("status", "started".into())]), 200);
            Ok(())
        }),
        _ => with_body(ex, agent_budget_body(), move |body| async move {
            let usd = match body.get("usd") {
                Some(Value::Number(usd)) => *usd,
                _ => 0.0,
            };
            manager.set_budget_cap(&id, usd)?;
            let answer = [("status", "set".into()), ("budgetCapUsd", usd.into())];
            send_json(&res, &object(answer), 200);
            Ok(())
        }),
    }
    true
}

const CONSOLIDATION_OFF: &str =
    "Memory consolidation is not active in the running Strada (MEMORY_CONSOLIDATION_ENABLED=false)";

/// `Failed to undo: ${error.message}`. The id is looked up as UTF-8, and the "not found"
/// that quotes it quotes it as it was asked.
fn undo_failed(log_id: &JsString, error: &AppError) -> Value {
    let quoted = format!(
        "Consolidation log entry not found: {}",
        log_id.to_string_lossy()
    );
    let mut text = JsString::from("Failed to undo: ");
    if error.message == quoted {
        text.push_str("Consolidation log entry not found: ");
        text.push(log_id);
    } else {
        text.push_str(&error.message);
    }
    text.into()
}

fn handle_memory_and_delegation_changes(
    url: &str,
    method: &str,
    ex: &Exchange,
    ctx: &Rc<RouteContext>,
) -> bool {
    if method != "POST"
        || !matches!(
            url,
            "/api/delegations/tier" | "/api/consolidation/run" | "/api/consolidation/undo"
        )
    {
        return false;
    }
    let res = ex.res.clone();
    let Some(daemon) = daemon_or_503(ctx, &res) else {
        return true;
    };
    if url == "/api/delegations/tier" {
        let Some(router) = daemon.tier_router.clone() else {
            send_json_error(
                &res,
                503,
                "Task delegation is not enabled in the running Strada",
            );
            return true;
        };
        with_body(ex, tier_body(), move |body| async move {
            let r#type = member(&body, "type");
            let tier = member(&body, "tier").to_string_lossy();
            // The schema has let only these four through.
            let tier = ModelTier::parse(&tier).unwrap_or(ModelTier::Local);
            router.set_override(&r#type.to_string_lossy(), tier)?;
            send_json(
                &res,
                &object([
                    ("status", "set".into()),
                    ("type", r#type.into()),
                    ("tier", tier.as_str().into()),
                ]),
                200,
            );
            Ok(())
        });
        return true;
    }
    let Some(engine) = daemon.consolidation_engine.clone() else {
        send_json_error(&res, 503, CONSOLIDATION_OFF);
        return true;
    };
    if url == "/api/consolidation/run" {
        let ctx = ctx.clone();
        with_body(ex, no_arguments(), move |_| async move {
            // One cycle, run to completion: a job, since it can take longer than any
            // client waits for one answer.
            start_daemon_job(&res, &ctx, "memory:consolidate", move || {
                Box::pin(async move { engine.run_cycle().await.map_err(|e| e.message) })
            });
            Ok(())
        });
    } else {
        with_body(ex, undo_body(), move |body| async move {
            let log_id = member(&body, "logId");
            if let Err(error) = engine.undo(log_id.clone()).await {
                send_json(
                    &res,
                    &object([("error", undo_failed(&log_id, &error))]),
                    409,
                );
                return Ok(());
            }
            let answer = [("status", "undone".into()), ("logId", log_id.into())];
            send_json(&res, &object(answer), 200);
            Ok(())
        });
    }
    true
}
