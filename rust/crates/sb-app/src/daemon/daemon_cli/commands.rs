//! The actions of the `strada daemon …` commands.

use sb_js::json::{Object, Value};
use sb_js::number::{parse_float, parse_int};

use super::client::{
    post_to_dashboard, read_agents, read_delegations, read_deployment, read_from_dashboard,
};
use super::jobs::run_remote_job;
use super::render::{self, format_duration, pad_right};
use super::wire::{self, is_true, list, maybe_number, maybe_text, members, object_of, text};
use super::{DaemonCliDeps, render::iso};
use crate::command_io::{Invocation, Io, Thrown};

const VALID_LEVELS: [&str; 5] = ["silent", "low", "medium", "high", "critical"];
const VALID_TIERS: [&str; 4] = ["local", "cheap", "standard", "premium"];

/// How many entries `/api/delegations` and `/api/deployment` include.
const DASHBOARD_DELEGATION_HISTORY: f64 = 20.0;
const DASHBOARD_DEPLOYMENT_HISTORY: f64 = 10.0;

const CONSOLIDATION_NOT_ACTIVE: &str = "Memory consolidation is not active in the running Strada (MEMORY_CONSOLIDATION_ENABLED=false, or daemon mode is off)";

/// `/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i`.
fn is_uuid(id: &str) -> bool {
    let groups: Vec<&str> = id.split('-').collect();
    groups.len() == 5
        && groups.iter().zip([8, 4, 4, 4, 12]).all(|(group, len)| {
            sb_js::len16(group) == len && group.bytes().all(|b| b.is_ascii_hexdigit())
        })
}

fn valid_agent_id(id: &str, io: &mut Io<'_, '_>) -> bool {
    if is_uuid(id) {
        return true;
    }
    io.fail("Invalid agent ID format. Expected UUID.");
    false
}

/// `parseInt(text, 10) || fallback`.
fn limit_of(given: Option<&str>, fallback: f64) -> f64 {
    let parsed = parse_int(given.unwrap_or_default(), 10);
    if parsed == 0.0 || parsed.is_nan() {
        fallback
    } else {
        parsed
    }
}

/// `history.slice(0, limit)`.
fn first<T>(entries: &[T], limit: f64) -> &[T] {
    let len = entries.len() as f64;
    let end = if limit < 0.0 {
        (len + limit).max(0.0)
    } else {
        limit.min(len)
    };
    entries.get(..end as usize).unwrap_or(entries)
}

fn number(value: f64) -> String {
    sb_js::number::number_to_string(value)
}

/// Runs the action of the command line's command.
pub async fn action(
    invocation: &Invocation,
    deps: &DaemonCliDeps,
    tty: bool,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    match invocation.command.as_str() {
        "daemon status" => status(deps, io).await,
        "daemon trigger" => trigger(invocation.argument(0), deps, io).await,
        "daemon reset" => reset(invocation.argument(0), deps, io).await,
        "daemon audit" => audit(invocation, deps, io).await,
        "daemon approve" => decide("approve", invocation.argument(0), deps, io).await,
        "daemon deny" => decide("deny", invocation.argument(0), deps, io).await,
        "daemon config" => config(deps, io).await,
        "daemon budget reset" => {
            let posted = post(
                "reset the daemon budget",
                "/api/daemon/budget/reset",
                Object::new(),
                deps,
                io,
            )
            .await?;
            if posted.is_some() {
                io.log("Budget counter reset");
            }
            Ok(())
        }
        "daemon digest" => digest(invocation.flag("--dry-run"), deps, io).await,
        "daemon notifications" => notifications(invocation, deps, io).await,
        "daemon notify" => notify(invocation, deps, io).await,
        "daemon memory:decay-status" => decay_status(invocation.flag("--json"), deps, io).await,
        "daemon chain:status" => chain_status(invocation.flag("--json"), deps, io).await,
        "daemon agent list" => agent_list(invocation.flag("--json"), deps, io).await,
        "daemon agent status" => {
            agent_status(invocation.argument(0), invocation.flag("--json"), deps, io).await
        }
        "daemon agent stop" => {
            agent_stop(invocation.argument(0), invocation.flag("--force"), deps, io).await
        }
        "daemon agent start" => agent_start(invocation.argument(0), deps, io).await,
        "daemon agent budget set" => {
            agent_budget_set(invocation.argument(0), invocation.argument(1), deps, io).await
        }
        "daemon delegation:history" => delegation_history(invocation, deps, io).await,
        "daemon delegation:stats" => delegation_stats(invocation.flag("--json"), deps, io).await,
        "daemon delegation:watch" => delegation_watch(deps, io).await,
        "daemon delegation:tier" => {
            delegation_tier(invocation.argument(0), invocation.argument(1), deps, io).await
        }
        "daemon memory:consolidation-status" => {
            consolidation_status(invocation.flag("--json"), deps, io).await
        }
        "daemon memory:consolidation-preview" => {
            consolidation_preview(invocation.flag("--json"), deps, io).await
        }
        "daemon memory:consolidate" => consolidate(invocation.flag("--force"), deps, tty, io).await,
        "daemon memory:consolidation-undo" => {
            consolidation_undo(invocation.argument(0), deps, io).await
        }
        "daemon deploy:status" => deploy_status(invocation.flag("--json"), deps, io).await,
        "daemon deploy:history" => deploy_history(invocation, deps, io).await,
        "daemon deploy:check" => {
            deploy_check(
                invocation.flag("--execute"),
                invocation.flag("--force"),
                deps,
                tty,
                io,
            )
            .await
        }
        "daemon job" => job(invocation.argument(0), deps, io).await,
        _ => Ok(()),
    }
}

/// A state change whose answer names what was done in `status`.
async fn post(
    what: &str,
    path: &str,
    body: Object,
    deps: &DaemonCliDeps,
    io: &mut Io<'_, '_>,
) -> Result<Option<Value>, Thrown> {
    post_to_dashboard(
        what,
        path,
        Value::Object(body),
        wire::status(),
        false,
        deps,
        io,
    )
    .await
}

async fn status(deps: &DaemonCliDeps, io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    let read = read_from_dashboard(
        "the daemon status",
        "/api/daemon",
        wire::daemon_status(),
        deps,
        io,
    )
    .await;
    if let Some((status, base_url)) = read {
        render::print_daemon_status(&status, &base_url, io);
    }
    Ok(())
}

async fn trigger(name: &str, deps: &DaemonCliDeps, io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    // A refusal (404, 409) carries the same answer the runtime would print.
    let body = [("name", Value::from(name))].into_iter().collect();
    let answer = post_to_dashboard(
        &format!("fire trigger '{name}'"),
        "/api/daemon/trigger",
        Value::Object(body),
        wire::trigger_fire(),
        true,
        deps,
        io,
    )
    .await?;
    if let Some(answer) = answer {
        render::print_trigger_fire(name, &answer, io);
    }
    Ok(())
}

async fn reset(name: &str, deps: &DaemonCliDeps, io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    let body = [("name", Value::from(name))].into_iter().collect();
    let what = format!("reset the circuit breaker for '{name}'");
    if post(&what, "/api/daemon/circuit/reset", body, deps, io)
        .await?
        .is_some()
    {
        io.log(&format!("Circuit breaker for '{name}' reset to CLOSED"));
    }
    Ok(())
}

async fn audit(
    invocation: &Invocation,
    deps: &DaemonCliDeps,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    let limit = limit_of(invocation.value("--limit").or(Some("20")), 20.0);
    let path = format!("/api/daemon/audit?limit={}", number(limit));
    let Some((data, _)) =
        read_from_dashboard("the audit log", &path, wire::audit(), deps, io).await
    else {
        return Ok(());
    };
    if !is_true(&data, "enabled") {
        io.log(&text(&data, "reason"));
        return Ok(());
    }
    render::print_audit_log(list(&data, "entries"), io)
}

async fn decide(
    action: &str,
    raw_id: &str,
    deps: &DaemonCliDeps,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    if !is_uuid(raw_id) {
        io.fail("Invalid approval ID format. Expected UUID.");
        return Ok(());
    }
    let id = raw_id.to_ascii_lowercase();
    // A decision that did not land (expired, already decided) is a 409 naming it.
    let path = format!("/api/daemon/approvals/{id}/{action}");
    let what = format!("{action} {id}");
    if let Some(answer) = post(&what, &path, Object::new(), deps, io).await? {
        io.log(&format!("Approval {id} {}.", text(&answer, "status")));
    }
    Ok(())
}

async fn config(deps: &DaemonCliDeps, io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    let Some((data, base_url)) = read_from_dashboard(
        "the daemon settings",
        "/api/config",
        wire::config(),
        deps,
        io,
    )
    .await
    else {
        return Ok(());
    };
    let empty = Object::new();
    let flat = members(&data, "config").unwrap_or(&empty);
    if !flat
        .keys()
        .any(|key| key.to_string_lossy().starts_with("daemon."))
    {
        io.fail(&format!(
            "Cannot read the daemon settings: the dashboard at {base_url} reported no daemon configuration."
        ));
        return Ok(());
    }
    render::print_daemon_config(flat, io)
}

async fn digest(dry_run: bool, deps: &DaemonCliDeps, io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    if dry_run {
        // A dry run only reads: the digest as it would be sent now.
        let Some((data, _)) = read_from_dashboard(
            "the digest preview",
            "/api/daemon/digest/preview",
            wire::digest_preview(),
            deps,
            io,
        )
        .await
        else {
            return Ok(());
        };
        if !is_true(&data, "enabled") {
            io.log(&text(&data, "reason"));
            return Ok(());
        }
        render::print_digest_preview(&text(&data, "markdown"), io);
        return Ok(());
    }
    let answer = post_to_dashboard(
        "send the digest",
        "/api/daemon/digest/send",
        Value::Object(Object::new()),
        wire::digest_send(),
        false,
        deps,
        io,
    )
    .await?;
    if let Some(answer) = answer {
        let status = text(&answer, "status");
        let reason = maybe_text(&answer, "reason")
            .unwrap_or_else(|| format!("the running Strada answered '{status}'"));
        render::print_digest_delivery(status == "sent", &reason, io);
    }
    Ok(())
}

async fn notifications(
    invocation: &Invocation,
    deps: &DaemonCliDeps,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    let limit = limit_of(invocation.value("--limit").or(Some("20")), 20.0);
    let given = invocation
        .value("--level")
        .filter(|level| !level.is_empty());
    let filter = given.filter(|level| VALID_LEVELS.contains(level));
    if let Some(level) = given
        && filter.is_none()
    {
        io.fail(&format!(
            "Invalid level filter: {level}. Must be one of: {}",
            VALID_LEVELS.join(", ")
        ));
        return Ok(());
    }
    // `URLSearchParams`: of what a number and a level are written with, only `+` is escaped.
    let mut query = format!("limit={}", number(limit).replace('+', "%2B"));
    if let Some(level) = filter {
        query.push_str("&level=");
        query.push_str(level);
    }
    let path = format!("/api/daemon/notifications?{query}");
    let Some((data, _)) = read_from_dashboard(
        "the notification history",
        &path,
        wire::notifications(),
        deps,
        io,
    )
    .await
    else {
        return Ok(());
    };
    if !is_true(&data, "enabled") {
        io.log(&text(&data, "reason"));
        return Ok(());
    }
    render::print_notifications(list(&data, "entries"), io)
}

async fn notify(
    invocation: &Invocation,
    deps: &DaemonCliDeps,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    let level = invocation.value("--level").unwrap_or_default();
    let message = invocation.value("--message").unwrap_or_default();
    if !VALID_LEVELS.contains(&level) {
        io.fail(&format!(
            "Invalid level: {level}. Must be one of: {}",
            VALID_LEVELS.join(", ")
        ));
        return Ok(());
    }
    let body = object_of([("level", level.into()), ("message", message.into())]);
    let answer = post_to_dashboard(
        "send the notification",
        "/api/daemon/notify",
        body,
        wire::notify(),
        false,
        deps,
        io,
    )
    .await?;
    let Some(answer) = answer else {
        return Ok(());
    };
    if answer.get("deliveredTo").is_none() {
        io.log(&format!(
            "Notification accepted by the running Strada (level: {level}); it did not say where it went"
        ));
        return Ok(());
    }
    let delivered: Vec<String> = list(&answer, "deliveredTo")
        .iter()
        .filter_map(Value::as_str)
        .map(sb_js::JsString::to_string_lossy)
        .collect();
    let missed = maybe_text(&answer, "missed").filter(|m| !m.is_empty());
    render::print_notification_outcome(level, &delivered, missed.as_deref(), io);
    Ok(())
}

async fn decay_status(json: bool, deps: &DaemonCliDeps, io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    let Some((data, _)) = read_from_dashboard(
        "the memory decay status",
        "/api/maintenance",
        wire::maintenance(),
        deps,
        io,
    )
    .await
    else {
        return Ok(());
    };
    let decay = data.get("decay").cloned().unwrap_or(Value::Undefined);
    if !is_true(&decay, "enabled") {
        // The API cannot tell "disabled" from "this memory backend reports no decay".
        io.log(
            "Memory decay is not active in the running Strada (MEMORY_DECAY_ENABLED=false, or its memory backend reports no decay)",
        );
        return Ok(());
    }
    render::print_decay_stats(&decay, json, io)
}

async fn chain_status(json: bool, deps: &DaemonCliDeps, io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    let Some((data, _)) = read_from_dashboard(
        "the tool chain status",
        "/api/chain-resilience",
        wire::chain_resilience(),
        deps,
        io,
    )
    .await
    else {
        return Ok(());
    };
    if json {
        return io.print_json(&data);
    }
    render::print_chain_status(&data, io);
    Ok(())
}

async fn agent_list(json: bool, deps: &DaemonCliDeps, io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    let Some(agents) = read_agents(deps, io).await else {
        return Ok(());
    };
    if json {
        return io.print_json(&Value::Array(agents));
    }
    if agents.is_empty() {
        io.log("No active agents.");
        return Ok(());
    }
    render::print_agent_table(&agents, sb_rt::date_now(), io);
    Ok(())
}

async fn agent_status(
    id: &str,
    json: bool,
    deps: &DaemonCliDeps,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    if !valid_agent_id(id, io) {
        return Ok(());
    }
    let Some(agents) = read_agents(deps, io).await else {
        return Ok(());
    };
    let Some(agent) = agents.iter().find(|a| text(a, "id") == id) else {
        io.fail(&format!("Agent '{id}' not found."));
        return Ok(());
    };
    let used = wire::number_of(agent, "budgetUsed");
    let cap = wire::number_of(agent, "budgetCapUsd");
    let pct = if cap > 0.0 { used / cap } else { 0.0 };
    render::print_agent_detail(agent, used, pct, json, io)
}

async fn agent_stop(
    id: &str,
    force: bool,
    deps: &DaemonCliDeps,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    if !valid_agent_id(id, io) {
        return Ok(());
    }
    let body = if force {
        [("force", Value::Bool(true))].into_iter().collect()
    } else {
        Object::new()
    };
    let path = format!("/api/agents/{id}/stop");
    if post(&format!("stop agent '{id}'"), &path, body, deps, io)
        .await?
        .is_some()
    {
        let how = if force { " (force)" } else { "" };
        io.log(&format!("Agent '{id}' stopped{how}."));
    }
    Ok(())
}

async fn agent_start(id: &str, deps: &DaemonCliDeps, io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    if !valid_agent_id(id, io) {
        return Ok(());
    }
    let path = format!("/api/agents/{id}/start");
    let what = format!("start agent '{id}'");
    if post(&what, &path, Object::new(), deps, io).await?.is_some() {
        io.log(&format!("Agent '{id}' started."));
    }
    Ok(())
}

async fn agent_budget_set(
    id: &str,
    amount: &str,
    deps: &DaemonCliDeps,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    if !valid_agent_id(id, io) {
        return Ok(());
    }
    let usd = parse_float(amount);
    if !usd.is_finite() || usd <= 0.0 {
        io.fail("Invalid amount. Must be a positive number.");
        return Ok(());
    }
    let body = [("usd", Value::from(usd))].into_iter().collect();
    let path = format!("/api/agents/{id}/budget");
    let what = format!("set agent '{id}' budget cap");
    if post(&what, &path, body, deps, io).await?.is_some() {
        let cap = sb_js::number::to_fixed(usd, 2).map_err(|e| e.message)?;
        io.log(&format!("Agent '{id}' budget cap set to ${cap}."));
    }
    Ok(())
}

async fn delegation_history(
    invocation: &Invocation,
    deps: &DaemonCliDeps,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    let limit = limit_of(invocation.value("--limit").or(Some("20")), 20.0);
    let Some(read) = read_delegations(deps, io).await else {
        return Ok(());
    };
    let history = list(&read, "history");
    if history.len() as f64 == DASHBOARD_DELEGATION_HISTORY && limit > DASHBOARD_DELEGATION_HISTORY
    {
        io.error("The dashboard reports the 20 most recent delegations; showing those.");
    }
    render::print_delegation_history(
        first(history, limit),
        invocation.value("--type"),
        invocation.flag("--json"),
        io,
    )
}

async fn delegation_stats(
    json: bool,
    deps: &DaemonCliDeps,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    let Some(read) = read_delegations(deps, io).await else {
        return Ok(());
    };
    let stats = list(&read, "stats");
    if json {
        return io.print_json(&Value::Array(stats.to_vec()));
    }
    render::print_delegation_stats(stats, io)
}

async fn delegation_watch(deps: &DaemonCliDeps, io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    let Some(read) = read_delegations(deps, io).await else {
        return Ok(());
    };
    let active = list(&read, "active");
    if active.is_empty() {
        io.log("No active delegations");
        return Ok(());
    }
    let now = sb_rt::date_now();
    io.log("Active Delegations:");
    io.log(&format!(
        "{}{}{}",
        pad_right("Sub-Agent ID", 38),
        pad_right("Type", 20),
        pad_right("Duration", 12)
    ));
    io.log(&"-".repeat(70));
    for delegation in active {
        // The runtime's own measure when it sent one: no cross-process clock skew.
        let elapsed = maybe_number(delegation, "elapsedMs")
            .unwrap_or_else(|| now - wire::number_of(delegation, "startedAt"));
        io.log(&format!(
            "{}{}{}",
            pad_right(&text(delegation, "subAgentId"), 38),
            pad_right(&text(delegation, "type"), 20),
            pad_right(&format_duration(elapsed), 12)
        ));
    }
    Ok(())
}

async fn delegation_tier(
    kind: &str,
    tier: &str,
    deps: &DaemonCliDeps,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    if !VALID_TIERS.contains(&tier) {
        io.fail(&format!(
            "Invalid tier: {tier}. Must be one of: {}",
            VALID_TIERS.join(", ")
        ));
        return Ok(());
    }
    let body = [("type", Value::from(kind)), ("tier", Value::from(tier))]
        .into_iter()
        .collect();
    if post(
        "set the tier override",
        "/api/delegations/tier",
        body,
        deps,
        io,
    )
    .await?
    .is_some()
    {
        io.log(&format!(
            "Tier override set: {kind} -> {tier} (immediate effect, no restart needed)"
        ));
    }
    Ok(())
}

async fn consolidation_status(
    json: bool,
    deps: &DaemonCliDeps,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    let Some((data, _)) = read_from_dashboard(
        "the consolidation status",
        "/api/consolidation",
        wire::consolidation(),
        deps,
        io,
    )
    .await
    else {
        return Ok(());
    };
    if !is_true(&data, "enabled") {
        io.log(CONSOLIDATION_NOT_ACTIVE);
        return Ok(());
    }
    let stats = render::consolidation_stats(&data);
    if json {
        return io.print_json(&stats);
    }
    render::print_consolidation_status(&stats, io);
    Ok(())
}

async fn consolidation_preview(
    json: bool,
    deps: &DaemonCliDeps,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    let Some((data, _)) = read_from_dashboard(
        "the consolidation preview",
        "/api/consolidation/preview",
        wire::consolidation_preview(),
        deps,
        io,
    )
    .await
    else {
        return Ok(());
    };
    if !is_true(&data, "enabled") {
        io.log(CONSOLIDATION_NOT_ACTIVE);
        return Ok(());
    }
    let member = |key: &str| data.get(key).cloned().unwrap_or(Value::Undefined);
    let preview = object_of([
        ("clusters", member("clusters")),
        ("estimatedCostPerCluster", member("estimatedCostPerCluster")),
        ("totalEstimatedCost", member("totalEstimatedCost")),
    ]);
    render::print_consolidation_preview(&preview, json, io)
}

async fn consolidate(
    force: bool,
    deps: &DaemonCliDeps,
    tty: bool,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    render::print_consolidation_start(force, io);
    let result = run_remote_job(
        "run memory consolidation",
        "/api/consolidation/run",
        Object::new(),
        wire::consolidation_run(),
        deps,
        tty,
        io,
    )
    .await?;
    if let Some(result) = result {
        render::print_consolidation_result(&result, io);
    }
    Ok(())
}

async fn consolidation_undo(
    log_id: &str,
    deps: &DaemonCliDeps,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    let body = [("logId", Value::from(log_id))].into_iter().collect();
    let what = format!("undo consolidation '{log_id}'");
    if post(&what, "/api/consolidation/undo", body, deps, io)
        .await?
        .is_some()
    {
        io.log(&format!("Consolidation '{log_id}' undone successfully."));
    }
    Ok(())
}

async fn deploy_status(
    json: bool,
    deps: &DaemonCliDeps,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    let Some(read) = read_deployment(deps, io).await else {
        return Ok(());
    };
    let stats = read.get("stats").cloned().unwrap_or(Value::Undefined);
    if json {
        return io.print_json(&stats);
    }
    render::print_deployment_stats(&stats, io)
}

async fn deploy_history(
    invocation: &Invocation,
    deps: &DaemonCliDeps,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    let limit = limit_of(invocation.value("--limit").or(Some("10")), 10.0);
    let Some(read) = read_deployment(deps, io).await else {
        return Ok(());
    };
    let all = list(&read, "history");
    if all.len() as f64 == DASHBOARD_DEPLOYMENT_HISTORY && limit > DASHBOARD_DEPLOYMENT_HISTORY {
        io.error("The dashboard reports the 10 most recent deployments; showing those.");
    }
    let history = first(all, limit);
    if invocation.flag("--json") {
        return io.print_json(&Value::Array(history.to_vec()));
    }
    render::print_deployment_history(history, io)
}

/// As in the runtime, `--execute` proposes only with `--force`: the runtime is asked to propose
/// only then, so a check never turns into a proposal without the operator's say-so.
async fn deploy_check(
    execute: bool,
    force: bool,
    deps: &DaemonCliDeps,
    tty: bool,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    let body = if execute && force {
        [("propose", Value::Bool(true))].into_iter().collect()
    } else {
        Object::new()
    };
    io.log("Running readiness check...");
    // The check runs the project's tests: a job, polled until it is done.
    let result = run_remote_job(
        "run the readiness check",
        "/api/deployment/check",
        body,
        wire::deploy_check(),
        deps,
        tty,
        io,
    )
    .await?;
    let Some(result) = result else {
        return Ok(());
    };
    if result.get("enabled").is_some() {
        io.log(
            "Deployment is not active in the running Strada (DEPLOY_ENABLED=false, or daemon mode is off)",
        );
        return Ok(());
    }
    render::print_readiness(&result, io);
    if !execute || !is_true(&result, "ready") {
        return Ok(());
    }
    if !force {
        io.log("Use --force to propose deployment without interactive confirmation.");
        return Ok(());
    }
    io.log("Proposing deployment...");
    let outcome = render::remote_deploy_proposal(&result)
        .unwrap_or_else(|| Err("the running Strada did not say whether it proposed".to_owned()));
    render::print_deploy_proposal(&outcome, io);
    Ok(())
}

async fn job(id: &str, deps: &DaemonCliDeps, io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    if !is_uuid(id) {
        io.fail("Invalid job ID format. Expected UUID.");
        return Ok(());
    }
    let path = format!("/api/daemon/jobs/{}", id.to_ascii_lowercase());
    let read = read_from_dashboard(&format!("job {id}"), &path, wire::job(), deps, io).await;
    match read {
        Some((job, _)) => print_job(&job, io),
        None => Ok(()),
    }
}

/// The job's state, and its result printed as its command prints it.
fn print_job(job: &Value, io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    let started = wire::number_of(job, "startedAt");
    let took = maybe_number(job, "finishedAt")
        .map_or_else(|| "?".to_owned(), |at| format_duration(at - started));
    let (id, kind) = (text(job, "id"), text(job, "kind"));
    match text(job, "state").as_str() {
        "running" => {
            io.log(&format!(
                "Job {id} ({kind}): running since {}",
                iso(started)?
            ));
            return Ok(());
        }
        "failed" => {
            let why = maybe_text(job, "error").unwrap_or_else(|| "no reason given".to_owned());
            io.fail(&format!("Job {id} ({kind}): failed after {took}: {why}"));
            return Ok(());
        }
        _ => {}
    }
    io.log(&format!("Job {id} ({kind}): done in {took}"));
    let result = job.get("result").cloned().unwrap_or(Value::Undefined);
    if kind == "memory:consolidate" {
        if let Ok(parsed) = wire::consolidation_run().safe_parse(result.clone()) {
            render::print_consolidation_result(&parsed, io);
            return Ok(());
        }
    } else if kind == "deploy:check"
        && let Ok(parsed) = wire::deploy_check().safe_parse(result.clone())
        && parsed.get("enabled").is_none()
    {
        render::print_readiness(&parsed, io);
        if let Some(proposal) = render::remote_deploy_proposal(&parsed) {
            render::print_deploy_proposal(&proposal, io);
        }
        return Ok(());
    }
    if result == Value::Undefined {
        io.log("undefined");
        return Ok(());
    }
    io.print_json(&result)
}
