//! `dashboard/server-system-routes.ts`: maintenance, chains, agents, delegations,
//! consolidation, deployment, learning, configuration, tools, channels, sessions, logs, memory
//! and metrics. Goals, agent metrics and identity are in `server_system_rest` (W10-05).

use std::collections::HashMap;
use std::rc::Rc;

use sb_config::config::config_catalog::{build_config_catalog_entries, summarize_config_catalog};
use sb_contracts::AppError;
use sb_contracts::learning::chains::chain_types::{
    DEFAULT_RESILIENCE_CONFIG, chain_metadata_schema, chain_metadata_v2_schema,
};
use sb_contracts::learning::types::InstinctType;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_learning::learning::storage::learning_storage::{InstinctFilter, LearningStorage};
use sb_log::sanitize_secrets;
use sb_records::learning::learning_metrics::LearningMetrics;
use sb_rt::detach;

use super::json_views;
use super::server_daemon_control_routes::{deployment_check_body, start_daemon_job, with_body};
use super::server_system_rest::{handle_goals_and_metrics, handle_identity};
use super::server_types::{
    DashboardReadinessChecker, RouteContext, object, search_params, send_json, send_json_error,
};
use crate::channels::web::transport::http::{Exchange, Response};

/// Only truly running statuses count toward `activeTaskCount`.
const RUNNING_STATUSES: [&str; 2] = ["executing", "planning"];

fn failed(error: impl std::fmt::Display) -> AppError {
    AppError::new(error.to_string())
}

/// `maskSensitiveConfig`, handed in by the server.
pub type MaskConfig = fn(&Object) -> Object;

/// Tries to handle a system information route. True when it was handled.
pub fn handle_system_routes(
    url: &str,
    method: &str,
    ex: &Exchange,
    ctx: &Rc<RouteContext>,
    mask_sensitive_config: MaskConfig,
) -> Result<bool, AppError> {
    if handle_goals_and_metrics(url, ex, ctx)? {
        return Ok(true);
    }
    if handle_identity(url, ex, ctx) {
        return Ok(true);
    }
    let res = &ex.res;
    let get = method == "GET";
    let ok = |data: Value| send_json(res, &data, 200);
    match url {
        "/api/maintenance" => ok(maintenance(ctx)),
        "/api/chain-resilience" => ok(chain_resilience(ctx)),
        "/api/agents" => ok(agents(ctx)?),
        "/api/delegations" => ok(delegations(ctx)?),
        "/api/consolidation" => ok(consolidation(ctx)),
        "/api/deployment" if get => ok(deployment(ctx)),
        "/api/learning/health" if get => learning_health(res, ctx),
        "/api/deployment/check" if method == "POST" => deployment_check(ex, ctx),
        "/api/config" => {
            let config = ctx
                .config_snapshot
                .as_ref()
                .map_or_else(Object::new, |snapshot| snapshot());
            ok(config_report(mask_sensitive_config(&config)));
        }
        "/api/system/boot" => ok(object([(
            "bootReport",
            ctx.boot_report
                .as_ref()
                .map_or(Value::Null, json_views::boot_report),
        )])),
        "/api/tools" => ok(tools(ctx)?),
        "/api/channels" => ok(channels(ctx)),
        "/api/sessions" => ok(sessions(ctx)?),
        "/api/logs" => {
            // Entries are secret-sanitized when they are written.
            let logs = sb_log::logger::get_log_ring_buffer();
            let count = logs.len() as f64;
            ok(object([
                (
                    "logs",
                    Value::Array(logs.iter().map(|l| l.to_value()).collect()),
                ),
                ("count", count.into()),
            ]));
        }
        "/api/memory" => ok(memory(ctx)?),
        "/api/metrics" => ok(metrics(ctx)?),
        _ if get
            && (url == "/api/learning/decisions"
                || url.starts_with("/api/learning/decisions?")) =>
        {
            learning_decisions(url, res, ctx);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn learning_decisions(url: &str, res: &Response, ctx: &RouteContext) {
    let params = search_params(url);
    let parsed = sb_js::number::parse_int(params.get("limit").unwrap_or("100"), 10);
    let limit = if parsed.is_nan() || parsed == 0.0 {
        100.0
    } else {
        parsed.min(500.0)
    };
    let decisions = match &ctx.learning_storage {
        Some(storage) => storage.get_intervention_logs(None, Some(limit)),
        None => Ok(Vec::new()),
    };
    match decisions {
        Ok(decisions) => send_json(
            res,
            &object([("decisions", json_views::interventions(&decisions))]),
            200,
        ),
        Err(_) => send_json_error(res, 500, "Failed to fetch learning decisions"),
    }
}

fn learning_health(res: &Response, ctx: &Rc<RouteContext>) {
    let (res, ctx) = (res.clone(), ctx.clone());
    // The original imports the counters' module first: the answer is at least a tick later.
    detach("learning health", async move {
        sb_rt::yield_now().await;
        let aggregates = ctx
            .learning_storage
            .as_ref()
            .map(|storage| storage.get_health_aggregates())
            .transpose();
        match aggregates {
            Ok(aggregates) => {
                let aggregates = aggregates
                    .as_ref()
                    .map_or(Value::Null, json_views::health_aggregates);
                let body = object([("aggregates", aggregates), ("runtime", runtime_counters())]);
                send_json(&res, &body, 200);
            }
            Err(_) => send_json_error(&res, 500, "Failed to fetch learning health"),
        }
        Ok(())
    });
}

fn runtime_counters() -> Value {
    let counters = LearningMetrics::get_instance();
    let reflection = counters.get_reflection_stats();
    let consensus = counters.get_consensus_stats();
    let outcome = counters.get_outcome_stats();
    let disagreements = consensus.disagreements.into_iter().map(|d| {
        object([
            ("timestamp", d.timestamp.into()),
            ("strategy", d.strategy.into()),
            ("reasoning", d.reasoning.into()),
        ])
    });
    object([
        (
            "reflection",
            object([
                ("totalDone", reflection.total_done.into()),
                ("totalOverrides", reflection.total_overrides.into()),
                ("overrideRate", reflection.override_rate.into()),
            ]),
        ),
        (
            "consensus",
            object([
                ("totalVerifications", consensus.total_verifications.into()),
                ("agreementRate", consensus.agreement_rate.into()),
                ("disagreements", Value::Array(disagreements.collect())),
            ]),
        ),
        (
            "outcome",
            object([
                ("totalTracked", outcome.total_tracked.into()),
                ("successRate", outcome.success_rate.into()),
                ("instinctsUpdated", outcome.instincts_updated.into()),
            ]),
        ),
    ])
}

/// `POST /api/deployment/check`: the readiness check as a job, since it runs the project's
/// test command. With `{ propose: true }` it proposes the deployment as the command does.
fn deployment_check(ex: &Exchange, ctx: &Rc<RouteContext>) {
    let (res, ctx) = (ex.res.clone(), ctx.clone());
    with_body(ex, deployment_check_body(), move |body| async move {
        let Some(checker) = ctx.readiness_checker.clone() else {
            send_json(&res, &object([("enabled", Value::Bool(false))]), 200);
            return Ok(());
        };
        let propose = body.get("propose") == Some(&Value::Bool(true));
        let daemon = ctx.daemon_cli_context.clone();
        start_daemon_job(&res, &ctx, "deploy:check", move || {
            Box::pin(run_deployment_check(checker, daemon, propose))
        });
        Ok(())
    });
}

async fn run_deployment_check(
    checker: Rc<dyn DashboardReadinessChecker>,
    daemon: Option<Rc<crate::daemon::daemon_cli::DaemonContext>>,
    propose: bool,
) -> Result<Value, String> {
    use sb_daemon::daemon::propose_deployment::DeployProposalOutcome;

    let result = checker.check_readiness(true).await.map_err(|e| e.message)?;
    let mut out = json_views::readiness(&result);
    if !propose {
        return Ok(Value::Object(out));
    }
    if !result.ready {
        out.insert("proposed", Value::Bool(false));
        return Ok(Value::Object(out));
    }
    // `proposed` is what the deploy trigger's fire did, not that a trigger exists.
    let proposal = match &daemon {
        Some(daemon) => daemon
            .heartbeat_loop
            .propose_deployment(daemon.deploy_trigger.as_ref(), result)
            .map_err(|e| e.message)?,
        None => DeployProposalOutcome::NotProposed {
            reason: "daemon mode is not enabled in the running Strada".to_owned(),
        },
    };
    match proposal {
        DeployProposalOutcome::Proposed => {
            out.insert("proposed", Value::Bool(true));
        }
        DeployProposalOutcome::NotProposed { reason } => {
            out.insert("proposed", Value::Bool(false));
            out.insert("proposalRefused", reason);
        }
    }
    Ok(Value::Object(out))
}

/// The masked snapshot with its catalog entries.
fn config_report(masked: Object) -> Value {
    let entries = build_config_catalog_entries(&masked);
    let summary = summarize_config_catalog(&entries);
    let entries = entries.iter().map(|e| {
        object([
            ("key", e.key.clone().into()),
            ("value", e.value.clone()),
            ("category", e.category.clone().into()),
            ("tier", e.tier.as_str().into()),
            ("description", e.description.clone().into()),
        ])
    });
    let entries = Value::Array(entries.collect());
    object([
        ("config", Value::Object(masked)),
        ("entries", entries),
        (
            "summary",
            object([
                ("core", summary.core.into()),
                ("advanced", summary.advanced.into()),
                ("experimental", summary.experimental.into()),
            ]),
        ),
    ])
}

/// `ctx.metrics.getSnapshot(ctx.getMemoryStats())`, which hands the memory's object on whole.
fn snapshot_value(ctx: &RouteContext) -> Result<Value, AppError> {
    let stats = (ctx.get_memory_stats)()?;
    let mut snapshot = ctx.metrics.get_snapshot(None).to_value();
    if let Some(stats) = stats
        && let Value::Object(members) = &mut snapshot
    {
        members.insert("memoryStats", stats);
    }
    Ok(snapshot)
}

fn tools(ctx: &RouteContext) -> Result<Value, AppError> {
    let tools = match &ctx.tool_registry {
        Some(registry) => registry.get_all_tools()?,
        None => Vec::new(),
    };
    let snapshot = snapshot_value(ctx)?;
    let count = tools.len() as f64;
    let mut out = Object::new();
    out.insert("tools", Value::Array(tools));
    out.insert("count", count);
    for (from, to) in [
        ("toolCallCounts", "callCounts"),
        ("toolErrorCounts", "errorCounts"),
    ] {
        if let Some(value) = snapshot.as_object().and_then(|s| s.get(from)) {
            out.insert(to, value.clone());
        }
    }
    // Tool errors may carry keys or connection strings out of exception messages.
    let mut recent = Object::new();
    for (tool, errors) in ctx.metrics.get_recent_tool_errors() {
        let mut list = Vec::new();
        for error in errors.borrow().iter() {
            list.push(object([
                (
                    "message",
                    sanitize_secrets(error.message.clone())
                        .map_err(failed)?
                        .into(),
                ),
                ("timestamp", error.timestamp.into()),
            ]));
        }
        recent.insert(tool, Value::Array(list));
    }
    out.insert("recentErrors", Value::Object(recent));
    Ok(Value::Object(out))
}

fn channels(ctx: &RouteContext) -> Value {
    let channel = ctx.channel.as_ref();
    let name = channel.map_or_else(|| "none".to_owned(), |c| c.name());
    let clients = channel.and_then(|c| c.client_count()).unwrap_or(0) as f64;
    let plural = if clients == 1.0 { "" } else { "s" };
    let detail = format!(
        "{} client{plural} connected",
        sb_js::number::number_to_string(clients)
    );
    let info = object([
        ("name", name.clone().into()),
        ("type", name.into()),
        ("enabled", Value::Bool(channel.is_some())),
        (
            "healthy",
            Value::Bool(channel.is_some_and(|c| c.is_healthy())),
        ),
        ("clients", clients.into()),
        ("detail", detail.into()),
    ]);
    object([("channels", Value::Array(vec![info]))])
}

struct Session {
    id: String,
    channel: String,
    started_at: f64,
    last_activity: f64,
    message_count: f64,
    active_task_count: f64,
}

fn sessions(ctx: &RouteContext) -> Result<Value, AppError> {
    let sessions = match &ctx.orchestrator_sessions {
        Some(sessions) => sessions.get_sessions()?,
        None => Vec::new(),
    };
    let channel_name = ctx
        .channel
        .as_ref()
        .map_or_else(|| "unknown".to_owned(), |c| c.name());
    let mut merged: Vec<Session> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for (chat_id, last_activity, message_count) in sessions {
        let session = Session {
            id: chat_id.clone(),
            channel: channel_name.clone(),
            started_at: last_activity,
            last_activity,
            message_count,
            active_task_count: 0.0,
        };
        match at.get(&chat_id) {
            Some(&found) => merged[found] = session,
            None => {
                at.insert(chat_id, merged.len());
                merged.push(session);
            }
        }
    }

    let tasks = match &ctx.task_manager {
        Some(manager) => manager.list_all_active_tasks()?,
        None => Vec::new(),
    };
    for task in tasks {
        if task.channel_type == "daemon" {
            continue;
        }
        let running = RUNNING_STATUSES.contains(&task.status.as_str());
        let running = f64::from(u8::from(running));
        match at.get(&task.chat_id) {
            Some(&found) => {
                let session = &mut merged[found];
                session.started_at = sb_js::number::js_min(session.started_at, task.created_at);
                session.last_activity =
                    sb_js::number::js_max(session.last_activity, task.updated_at);
                session.message_count = sb_js::number::js_max(session.message_count, 1.0);
                session.active_task_count += running;
            }
            None => {
                let channel = if task.channel_type.is_empty() {
                    channel_name.clone()
                } else {
                    task.channel_type.clone()
                };
                at.insert(task.chat_id.clone(), merged.len());
                merged.push(Session {
                    id: task.chat_id.clone(),
                    channel,
                    started_at: task.created_at,
                    last_activity: task.updated_at,
                    message_count: 1.0,
                    active_task_count: running,
                });
            }
        }
    }

    sb_js::sort_by(&mut merged, |left, right| {
        right.last_activity - left.last_activity
    });
    let count = merged.len() as f64;
    let list = merged.into_iter().map(|s| {
        object([
            ("id", s.id.into()),
            ("channel", s.channel.into()),
            ("startedAt", s.started_at.into()),
            ("lastActivity", s.last_activity.into()),
            ("messageCount", s.message_count.into()),
            ("activeTaskCount", s.active_task_count.into()),
        ])
    });
    Ok(object([
        ("sessions", Value::Array(list.collect())),
        ("count", count.into()),
    ]))
}

fn memory(ctx: &RouteContext) -> Result<Value, AppError> {
    let stats = (ctx.get_memory_stats)()?;
    let health = ctx
        .memory_manager
        .as_ref()
        .and_then(|memory| memory.get_health().ok());
    let mut out = match &stats {
        Some(Value::Object(stats)) => stats.clone(),
        _ => Object::new(),
    };
    out.insert(
        "health",
        health
            .as_ref()
            .map_or(Value::Null, json_views::memory_health),
    );
    Ok(object([("memory", Value::Object(out))]))
}

fn metrics(ctx: &RouteContext) -> Result<Value, AppError> {
    let mut out = snapshot_value(ctx)?;
    let active = match &ctx.task_manager {
        Some(manager) => manager.count_active_foreground_tasks(None)?,
        None => 0.0,
    };
    if active > ctx.metrics.get_active_sessions()
        && let Value::Object(out) = &mut out
    {
        out.insert("activeSessions", active);
    }
    Ok(out)
}

fn maintenance(ctx: &RouteContext) -> Value {
    let decay = ctx
        .memory_manager
        .as_ref()
        .and_then(|memory| memory.get_decay_stats())
        .and_then(Result::ok);
    let decay = decay.map_or_else(
        || {
            object([
                ("enabled", Value::Bool(false)),
                ("tiers", Value::Object(Object::new())),
                ("exemptDomains", Value::Array(Vec::new())),
                ("totalExempt", 0.0.into()),
            ])
        },
        |stats| json_views::decay_stats(&stats),
    );
    let pruning = object([
        ("retentionDays", ctx.trigger_fire_retention_days.into()),
        ("lastPrunedCount", 0.0.into()),
    ]);
    object([("decay", decay), ("pruning", pruning)])
}

fn chains(storage: &LearningStorage) -> Vec<Value> {
    let filter = InstinctFilter {
        r#type: Some(InstinctType::ToolChain),
        ..InstinctFilter::default()
    };
    let Ok(instincts) = storage.get_instincts(&filter) else {
        return Vec::new();
    };
    instincts
        .into_iter()
        .filter(|i| matches!(i.status.as_str(), "active" | "permanent"))
        .filter_map(|instinct| {
            let parsed = json::parse(&instinct.action.to_string_lossy()).ok()?;
            chain(&instinct.name, parsed, instinct.updated_at)
        })
        .collect()
}

/// One chain pattern: V2 first, then V1.
fn chain(name: &JsString, parsed: Value, updated_at: f64) -> Option<Value> {
    let number = |meta: &Object, name: &str| meta.get(name).cloned().unwrap_or(Value::Null);
    let length = |meta: &Object, name: &str| match meta.get(name) {
        Some(Value::Array(items)) => items.len() as f64,
        _ => 0.0,
    };
    let v2 = chain_metadata_v2_schema().safe_parse(parsed.clone()).ok();
    let (meta, steps, reversible, parallel) = if let Some(data) = v2 {
        let meta = data.as_object()?.clone();
        let steps = length(&meta, "steps");
        let reversible = meta.get("isFullyReversible") == Some(&Value::Bool(true));
        // A second step that depends on nothing runs beside the first.
        let parallel = match meta.get("steps") {
            Some(Value::Array(steps)) => steps.iter().skip(1).any(|step| {
                matches!(
                    step.as_object().and_then(|s| s.get("dependsOn")),
                    Some(Value::Array(on)) if on.is_empty()
                )
            }),
            _ => false,
        };
        (meta, steps, reversible, parallel)
    } else {
        let data = chain_metadata_schema().safe_parse(parsed).ok()?;
        let meta = data.as_object()?.clone();
        let steps = length(&meta, "toolSequence");
        (meta, steps, false, false)
    };
    Some(object([
        ("name", name.clone().into()),
        ("steps", steps.into()),
        ("rollbackCapable", Value::Bool(reversible)),
        ("parallelCapable", Value::Bool(parallel)),
        ("successRate", number(&meta, "successRate")),
        ("occurrences", number(&meta, "occurrences")),
        ("lastRun", updated_at.into()),
    ]))
}

fn chain_resilience(ctx: &RouteContext) -> Value {
    let chains = ctx
        .learning_storage
        .as_deref()
        .map_or_else(Vec::new, chains);
    let config = ctx
        .chain_resilience_config
        .clone()
        .unwrap_or(DEFAULT_RESILIENCE_CONFIG);
    object([
        ("chains", Value::Array(chains)),
        (
            "config",
            object([
                ("rollbackEnabled", Value::Bool(config.rollback_enabled)),
                ("parallelEnabled", Value::Bool(config.parallel_enabled)),
                ("maxParallelBranches", config.max_parallel_branches.into()),
                (
                    "compensationTimeoutMs",
                    config.compensation_timeout_ms.into(),
                ),
            ]),
        ),
    ])
}

fn disabled() -> Value {
    object([("enabled", Value::Bool(false))])
}

fn agents(ctx: &RouteContext) -> Result<Value, AppError> {
    let Some(manager) = &ctx.agent_manager else {
        return Ok(disabled());
    };
    let agents = manager.get_all_agents()?;
    let tracker = ctx.agent_budget_tracker.as_ref();
    let usages = tracker.map(|t| t.get_all_agent_usages()).transpose()?;
    let global = tracker.map(|t| t.get_global_usage(None)).transpose()?;
    let active = manager.get_active_count()?;
    let agents = agents.into_iter().map(|mut agent| {
        let used = usages
            .iter()
            .flatten()
            .find(|(id, _)| {
                agent
                    .as_object()
                    .and_then(|a| a.get("id"))
                    .and_then(Value::as_str)
                    == Some(&JsString::from(id.as_str()))
            })
            .map_or(0.0, |(_, used)| *used);
        if let Value::Object(agent) = &mut agent {
            agent.insert("budgetUsed", used);
        }
        agent
    });
    let global = global
        .filter(|g| !matches!(g, Value::Null | Value::Undefined))
        .unwrap_or_else(|| object([("usedUsd", 0.0.into()), ("pct", 0.0.into())]));
    Ok(object([
        ("enabled", Value::Bool(true)),
        ("activeCount", active.into()),
        ("agents", Value::Array(agents.collect())),
        ("globalBudget", global),
    ]))
}

fn delegations(ctx: &RouteContext) -> Result<Value, AppError> {
    let Some(log) = &ctx.delegation_log else {
        return Ok(disabled());
    };
    let now = super::clock::now();
    let active = match &ctx.delegation_manager {
        Some(manager) => manager.get_active_delegations(None)?,
        None => Vec::new(),
    };
    let active = active.into_iter().map(|mut delegation| {
        if let Value::Object(members) = &mut delegation {
            let started = match members.get("startedAt") {
                Some(Value::Number(started)) => *started,
                _ => f64::NAN,
            };
            members.insert("elapsedMs", now - started);
        }
        delegation
    });
    let active = Value::Array(active.collect());
    Ok(object([
        ("enabled", Value::Bool(true)),
        ("active", active),
        ("history", Value::Array(log.get_history(Some(20.0))?)),
        ("stats", Value::Array(log.get_stats()?)),
    ]))
}

fn consolidation(ctx: &RouteContext) -> Value {
    let Some(engine) = &ctx.consolidation_engine else {
        return disabled();
    };
    let mut out = Object::new();
    out.insert("enabled", Value::Bool(true));
    match engine.get_stats() {
        Ok(stats) => {
            if let Some(stats) = stats.as_object() {
                for (name, value) in stats.iter() {
                    out.insert(name.clone(), value.clone());
                }
            }
        }
        Err(_) => {
            out.insert("perTier", Value::Object(Object::new()));
            out.insert("lifetimeSavings", 0.0);
            out.insert("totalRuns", 0.0);
            out.insert("totalCostUsd", 0.0);
        }
    }
    Value::Object(out)
}

fn deployment(ctx: &RouteContext) -> Value {
    let Some(executor) = &ctx.deployment_executor else {
        return disabled();
    };
    let read = executor
        .get_stats()
        .and_then(|stats| Ok((stats, executor.get_history(Some(10.0))?)));
    let (stats, history) = read.unwrap_or_else(|_| (Value::Object(Object::new()), Vec::new()));
    object([
        ("enabled", Value::Bool(true)),
        ("stats", stats),
        ("history", Value::Array(history)),
    ])
}
