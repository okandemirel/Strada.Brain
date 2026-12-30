//! The printers. Each takes a parsed answer of the dashboard and writes what the command prints.

use sb_js::date::{parse, time_clip, to_iso_string};
use sb_js::json::Value;
use sb_js::json::truthy;
use sb_js::number::{number_to_string, round, to_fixed};
use sb_js::{DepthGuard, len16, slice16, template_string};

use super::wire::{is_true, list, maybe_number, maybe_text, members, number_of, object_of, text};
use crate::command_io::{Io, Thrown};

pub fn pad_right(text: &str, width: usize) -> String {
    format!("{text}{}", " ".repeat(width.saturating_sub(len16(text))))
}

fn pad_left(text: &str, width: usize) -> String {
    format!("{}{text}", " ".repeat(width.saturating_sub(len16(text))))
}

fn row(cells: &[(&str, usize)]) -> String {
    cells
        .iter()
        .map(|(cell, width)| pad_right(cell, *width))
        .collect()
}

fn fixed(value: f64, digits: u32) -> String {
    to_fixed(value, digits).unwrap_or_default()
}

fn num(value: f64) -> String {
    number_to_string(value)
}

/// `new Date(ms).toISOString()`.
pub fn iso(ms: f64) -> Result<String, Thrown> {
    to_iso_string(time_clip(ms)).ok_or_else(|| "Invalid time value".to_owned())
}

/// `String(value)`.
fn string_of(value: &Value) -> Result<String, Thrown> {
    template_string(value, &mut DepthGuard::new(1_000)).map_err(|e| e.message)
}

/// `new Date(value).toISOString()` of whatever the runtime sent.
fn iso_of(value: Option<&Value>) -> Result<String, Thrown> {
    let ms = match value {
        None | Some(Value::Undefined) => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::Number(n)) => *n,
        Some(Value::String(s)) => parse(&s.to_string_lossy()),
        Some(other) => {
            let primitive = string_of(other)?;
            parse(&primitive)
        }
    };
    iso(ms)
}

pub fn format_duration(ms: f64) -> String {
    let s = (ms / 1000.0).floor();
    let m = (s / 60.0).floor();
    let h = (m / 60.0).floor();
    let d = (h / 24.0).floor();
    if d > 0.0 {
        return format!("{}d {}h", num(d), num(h % 24.0));
    }
    if h > 0.0 {
        return format!("{}h {}m", num(h), num(m % 60.0));
    }
    if m > 0.0 {
        return format!("{}m {}s", num(m), num(s % 60.0));
    }
    format!("{}s", num(s))
}

pub fn print_trigger_fire(name: &str, outcome: &Value, io: &mut Io<'_, '_>) {
    match text(outcome, "status").as_str() {
        "submitted" => io.log(&format!(
            "Trigger '{name}' fired manually: task {} submitted",
            text(outcome, "taskId")
        )),
        "approval" => io.log(&format!(
            "Trigger '{name}' fired manually: its action is waiting for approval (pending approvals: strada daemon status)"
        )),
        "refused" => io.fail(&format!(
            "Trigger '{name}' did not fire: {}",
            text(outcome, "reason")
        )),
        "not_found" => io.fail(&format!("Trigger '{name}' not found")),
        _ => {}
    }
}

pub fn print_digest_delivery(delivered: bool, reason: &str, io: &mut Io<'_, '_>) {
    if delivered {
        io.log("Digest sent to active channel");
        return;
    }
    io.fail(&format!("Digest not delivered: {reason}"));
}

pub fn print_digest_preview(markdown: &str, io: &mut Io<'_, '_>) {
    io.log("--- Digest Preview (dry-run) ---");
    io.log(markdown);
    io.log("--- End Preview ---");
}

/// A test notification exists to test delivery: anything it missed is a failure.
pub fn print_notification_outcome(
    level: &str,
    delivered_to: &[String],
    missed: Option<&str>,
    io: &mut Io<'_, '_>,
) {
    if delivered_to.is_empty() {
        io.fail(&format!(
            "Notification not delivered (level: {level}): {}",
            missed.unwrap_or("no reason given")
        ));
        return;
    }
    io.log(&format!(
        "Notification sent (level: {level}) to: {}",
        delivered_to.join(", ")
    ));
    if let Some(missed) = missed {
        io.fail(&format!(
            "Not delivered everywhere this level is routed: {missed}"
        ));
    }
}

pub fn print_audit_log(entries: &[Value], io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    if entries.is_empty() {
        io.log("No audit entries found.");
        return Ok(());
    }
    io.log("Recent Audit Log:");
    io.log(&row(&[
        ("Timestamp", 25),
        ("Tool", 20),
        ("Decision", 12),
        ("Decided By", 15),
        ("Trigger", 20),
    ]));
    io.log(&"-".repeat(92));
    for entry in entries {
        let ts = iso(number_of(entry, "timestamp"))?;
        let decided_by = maybe_text(entry, "decidedBy").unwrap_or_else(|| "-".to_owned());
        let trigger = maybe_text(entry, "triggerName").unwrap_or_else(|| "-".to_owned());
        io.log(&row(&[
            (&ts, 25),
            (&text(entry, "toolName"), 20),
            (&text(entry, "decision"), 12),
            (&decided_by, 15),
            (&trigger, 20),
        ]));
    }
    Ok(())
}

fn strings(value: &Value, key: &str) -> Vec<String> {
    list(value, key)
        .iter()
        .map(|item| {
            item.as_str()
                .map(sb_js::JsString::to_string_lossy)
                .unwrap_or_default()
        })
        .collect()
}

pub fn print_notifications(entries: &[Value], io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    if entries.is_empty() {
        io.log("No notification history found.");
        return Ok(());
    }
    io.log("Recent Notifications:");
    io.log(&row(&[
        ("Timestamp", 25),
        ("Level", 10),
        ("Title", 35),
        ("Delivered To", 20),
    ]));
    io.log(&"-".repeat(90));
    for entry in entries {
        let ts = iso(number_of(entry, "createdAt"))?;
        let mut delivered = strings(entry, "deliveredTo").join(", ");
        if delivered.is_empty() {
            "-".clone_into(&mut delivered);
        }
        let title = text(entry, "title");
        let title = slice16(&title, 0, Some(34));
        io.log(&row(&[
            (&ts, 25),
            (&text(entry, "urgency"), 10),
            (&title, 35),
            (&delivered, 20),
        ]));
    }
    Ok(())
}

pub fn print_consolidation_preview(
    preview: &Value,
    json: bool,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    if json {
        return io.print_json(preview);
    }
    let clusters = list(preview, "clusters");
    if clusters.is_empty() {
        io.log("No clusters found for consolidation.");
        return Ok(());
    }
    io.log("Consolidation Preview:");
    io.log("");
    io.log(&row(&[
        ("Cluster Seed", 38),
        ("Members", 10),
        ("Tier", 14),
        ("Similarity", 14),
    ]));
    io.log(&"-".repeat(76));
    for cluster in clusters {
        let seed = text(cluster, "seedId");
        let seed = slice16(&seed, 0, Some(36));
        let members = list(cluster, "memberIds").len().to_string();
        io.log(&row(&[
            (&seed, 38),
            (&members, 10),
            (&text(cluster, "tier"), 14),
            (&fixed(number_of(cluster, "avgSimilarity"), 3), 14),
        ]));
    }
    io.log("");
    io.log(&format!("Total clusters: {}", clusters.len()));
    io.log(&format!(
        "Estimated cost: ${} (${}/cluster)",
        fixed(number_of(preview, "totalEstimatedCost"), 4),
        fixed(number_of(preview, "estimatedCostPerCluster"), 4)
    ));
    Ok(())
}

pub fn print_consolidation_start(force: bool, io: &mut Io<'_, '_>) {
    io.log(if force {
        "Running consolidation (forced)..."
    } else {
        "Running consolidation (use --force to bypass idle check)..."
    });
}

pub fn print_consolidation_result(result: &Value, io: &mut Io<'_, '_>) {
    io.log(&format!("Status: {}", text(result, "status")));
    io.log(&format!(
        "Processed: {} clusters",
        num(number_of(result, "processed"))
    ));
    io.log(&format!(
        "Remaining: {}",
        num(number_of(result, "remaining"))
    ));
    io.log(&format!(
        "Clusters found: {}",
        num(number_of(result, "clustersFound"))
    ));
    io.log(&format!(
        "Cost: ${}",
        fixed(number_of(result, "costUsd"), 4)
    ));
}

pub fn print_readiness(result: &Value, io: &mut Io<'_, '_>) {
    let yes_no = |key: &str| if is_true(result, key) { "YES" } else { "NO" };
    io.log(&format!("Ready: {}", yes_no("ready")));
    io.log(&format!(
        "  Tests: {}",
        if is_true(result, "testPassed") {
            "PASS"
        } else {
            "FAIL"
        }
    ));
    io.log(&format!("  Git clean: {}", yes_no("gitClean")));
    io.log(&format!("  Branch match: {}", yes_no("branchMatch")));
    if let Some(reason) = maybe_text(result, "reason").filter(|r| !r.is_empty()) {
        io.log(&format!("  Reason: {reason}"));
    }
}

/// What a `deploy:check` answer says of the proposal: `None` when none was asked for on a ready
/// project, `Some(Ok)` when it was made, `Some(Err)` why it was not.
pub fn remote_deploy_proposal(result: &Value) -> Option<Result<(), String>> {
    if is_true(result, "proposed") {
        return Some(Ok(()));
    }
    if !is_true(result, "ready") || result.get("proposed").is_none() {
        return None;
    }
    Some(Err(maybe_text(result, "proposalRefused").unwrap_or_else(
        || "the running Strada did not say why".to_owned(),
    )))
}

pub fn print_deploy_proposal(outcome: &Result<(), String>, io: &mut Io<'_, '_>) {
    match outcome {
        Ok(()) => io.log("Deployment proposed via approval queue."),
        Err(reason) => io.fail(&format!("Deployment not proposed: {reason}")),
    }
}

/// The settings table of `daemon config`, from the runtime's flattened configuration.
pub fn print_daemon_config(flat: &sb_js::json::Object, io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    let get = |setting: &str| flat.get(format!("daemon.{setting}"));
    let value_of = |setting: &str| -> Result<String, Thrown> {
        match get(setting) {
            None | Some(Value::Undefined | Value::Null) => Ok("-".to_owned()),
            Some(value) => string_of(value),
        }
    };
    let tool_list = match get("security.autoApproveTools").and_then(Value::as_array) {
        Some(tools) => tools
            .iter()
            .map(string_of)
            .collect::<Result<Vec<_>, _>>()?
            .join(", "),
        None => String::new(),
    };
    let daily_budget = get("budget.dailyBudgetUsd");
    let limit_scope = get("budget.limitScope");

    io.log("Daemon Configuration:");
    io.log(&row(&[("Setting", 35), ("Value", 20), ("Env Var", 40)]));
    io.log(&"-".repeat(95));

    let tools = format!(
        "{} [not enforced]",
        if tool_list.is_empty() {
            "(none)"
        } else {
            &tool_list
        }
    );
    let budget = match daily_budget {
        None | Some(Value::Undefined | Value::Null) => "unlimited".to_owned(),
        Some(value) => {
            let scope = limit_scope
                .and_then(Value::as_str)
                .map_or_else(|| "system".to_owned(), sb_js::JsString::to_string_lossy);
            format!("{} ({scope} spend)", string_of(value)?)
        }
    };
    let rows = [
        (
            "heartbeat.intervalMs",
            value_of("heartbeat.intervalMs")?,
            "STRADA_DAEMON_INTERVAL_MS",
        ),
        (
            "heartbeat.heartbeatFile",
            value_of("heartbeat.heartbeatFile")?,
            "STRADA_DAEMON_HEARTBEAT_FILE",
        ),
        (
            "heartbeat.idlePause",
            value_of("heartbeat.idlePause")?,
            "STRADA_DAEMON_IDLE_PAUSE",
        ),
        (
            "security.approvalTimeoutMin",
            value_of("security.approvalTimeoutMin")?,
            "STRADA_DAEMON_APPROVAL_TIMEOUT_MINUTES",
        ),
        (
            "security.autoApproveTools",
            tools,
            "STRADA_DAEMON_AUTO_APPROVE_TOOLS",
        ),
        (
            "budget.dailyBudgetUsd",
            budget,
            "STRADA_DAEMON_DAILY_BUDGET",
        ),
        (
            "budget.warnPct",
            value_of("budget.warnPct")?,
            "STRADA_DAEMON_BUDGET_WARN_PCT",
        ),
        (
            "backoff.baseCooldownMs",
            value_of("backoff.baseCooldownMs")?,
            "STRADA_DAEMON_BACKOFF_BASE",
        ),
        (
            "backoff.maxCooldownMs",
            value_of("backoff.maxCooldownMs")?,
            "STRADA_DAEMON_BACKOFF_MAX",
        ),
        (
            "backoff.failureThreshold",
            value_of("backoff.failureThreshold")?,
            "STRADA_DAEMON_FAILURE_THRESHOLD",
        ),
        ("timezone", value_of("timezone")?, "STRADA_DAEMON_TIMEZONE"),
    ];
    for (setting, value, env_var) in rows {
        io.log(&row(&[(setting, 35), (&value, 20), (env_var, 40)]));
    }
    Ok(())
}

const TIERS: [&str; 3] = ["working", "ephemeral", "persistent"];

/// `name.charAt(0).toUpperCase() + name.slice(1)` of the three tier names.
fn display_name(name: &str) -> String {
    let mut chars = name.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_ascii_uppercase().to_string() + chars.as_str()
    })
}

pub fn print_decay_stats(stats: &Value, json: bool, io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    if json {
        return io.print_json(stats);
    }
    io.log("Memory Decay Status:");
    io.log("");
    io.log(&format!(
        "{}{}{}{}{}",
        pad_right("Tier", 14),
        pad_left("Entries", 10),
        pad_left("Avg Score", 12),
        pad_left("At Floor", 10),
        pad_left("Lambda", 10)
    ));
    io.log(&"-".repeat(56));
    for name in TIERS {
        let Some(tier) = members(stats, "tiers").and_then(|tiers| tiers.get(name)) else {
            continue;
        };
        io.log(&format!(
            "{}{}{}{}{}",
            pad_right(&display_name(name), 14),
            pad_left(&num(number_of(tier, "entries")), 10),
            pad_left(&fixed(number_of(tier, "avgScore"), 2), 12),
            pad_left(&num(number_of(tier, "atFloor")), 10),
            pad_left(&fixed(number_of(tier, "lambda"), 2), 10)
        ));
    }
    io.log("");
    let exempt = strings(stats, "exemptDomains");
    if !exempt.is_empty() {
        io.log(&format!(
            "Exempt domains: {} ({} entries)",
            exempt.join(", "),
            num(number_of(stats, "totalExempt"))
        ));
    }
    Ok(())
}

pub fn print_consolidation_status(stats: &Value, io: &mut Io<'_, '_>) {
    io.log("Memory Consolidation Status:");
    io.log("");
    io.log(&format!(
        "{}{}{}{}",
        pad_right("Tier", 14),
        pad_left("Total", 10),
        pad_left("Clustered", 12),
        pad_left("Pending", 10)
    ));
    io.log(&"-".repeat(46));
    for name in TIERS {
        let Some(tier) = members(stats, "perTier").and_then(|tiers| tiers.get(name)) else {
            continue;
        };
        io.log(&format!(
            "{}{}{}{}",
            pad_right(&display_name(name), 14),
            pad_left(&num(number_of(tier, "total")), 10),
            pad_left(&num(number_of(tier, "clustered")), 12),
            pad_left(&num(number_of(tier, "pending")), 10)
        ));
    }
    io.log("");
    io.log(&format!(
        "Lifetime: {} runs, {} entries saved, ${} total cost",
        num(number_of(stats, "totalRuns")),
        num(number_of(stats, "lifetimeSavings")),
        fixed(number_of(stats, "totalCostUsd"), 4)
    ));
}

fn enabled_disabled(value: &Value, key: &str) -> &'static str {
    if is_true(value, key) {
        "enabled"
    } else {
        "disabled"
    }
}

/// `name.length > limit + 2 ? name.slice(0, limit) + ".." : name`.
fn shortened(name: &str, keep: usize) -> String {
    if len16(name) > keep + 2 {
        format!("{}..", slice16(name, 0, Some(keep as i64)))
    } else {
        name.to_owned()
    }
}

pub fn print_chain_status(data: &Value, io: &mut Io<'_, '_>) {
    let chains = list(data, "chains");
    if chains.is_empty() {
        io.log("No active tool chains");
        return;
    }
    // The API reports each chain's step count, not its graph: there is no topology column.
    io.log("Tool Chain Resilience Status:");
    io.log("");
    io.log(&row(&[
        ("Name", 25),
        ("Steps", 7),
        ("Rollback", 10),
        ("Parallel", 10),
        ("Success", 10),
        ("Runs", 8),
    ]));
    io.log(&"-".repeat(70));
    let yes_no = |value: &Value, key: &str| if is_true(value, key) { "Yes" } else { "No" };
    for chain in chains {
        let success = format!("{}%", fixed(number_of(chain, "successRate") * 100.0, 1));
        io.log(&row(&[
            (&shortened(&text(chain, "name"), 22), 25),
            (&num(number_of(chain, "steps")), 7),
            (yes_no(chain, "rollbackCapable"), 10),
            (yes_no(chain, "parallelCapable"), 10),
            (&success, 10),
            (&num(number_of(chain, "occurrences")), 8),
        ]));
    }
    io.log("");
    let null = Value::Null;
    let config = data.get("config").unwrap_or(&null);
    io.log(&format!(
        "Rollback: {} | Parallel: {} | Max Branches: {} | Timeout: {}ms",
        enabled_disabled(config, "rollbackEnabled"),
        enabled_disabled(config, "parallelEnabled"),
        num(number_of(config, "maxParallelBranches")),
        num(number_of(config, "compensationTimeoutMs"))
    ));
}

pub fn print_agent_table(agents: &[Value], now: f64, io: &mut Io<'_, '_>) {
    io.log("Agent Sessions:");
    io.log(&row(&[
        ("ID", 38),
        ("Channel", 16),
        ("Status", 18),
        ("Budget", 22),
        ("Memory", 10),
        ("Uptime", 12),
    ]));
    io.log(&"-".repeat(116));
    for agent in agents {
        let used = number_of(agent, "budgetUsed");
        let cap = number_of(agent, "budgetCapUsd");
        let pct = if cap > 0.0 {
            fixed((used / cap) * 100.0, 0)
        } else {
            "0".to_owned()
        };
        let budget = format!("${} / ${} ({pct}%)", fixed(used, 2), fixed(cap, 2));
        let channel = format!(
            "{}:{}",
            text(agent, "channelType"),
            slice16(&text(agent, "chatId"), 0, Some(8))
        );
        let uptime = format_duration(now - number_of(agent, "createdAt"));
        io.log(&row(&[
            (&text(agent, "id"), 38),
            (&channel, 16),
            (&text(agent, "status"), 18),
            (&budget, 22),
            (&num(number_of(agent, "memoryEntryCount")), 10),
            (&uptime, 12),
        ]));
    }
}

pub fn print_agent_detail(
    agent: &Value,
    used_usd: f64,
    pct: f64,
    json: bool,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    let created = number_of(agent, "createdAt");
    if json {
        let mut detail = match agent {
            Value::Object(found) => found.clone(),
            _ => sb_js::json::Object::new(),
        };
        detail.insert("budgetUsed", used_usd);
        detail.insert("budgetPct", pct);
        detail.insert("uptimeMs", sb_rt::date_now() - created);
        return io.print_json(&Value::Object(detail));
    }
    // `uptimeMs` of the object read the clock before the lines below do.
    io.log(&format!("Agent: {}", text(agent, "id")));
    io.log(&format!("  Key:           {}", text(agent, "key")));
    io.log(&format!("  Channel:       {}", text(agent, "channelType")));
    io.log(&format!("  Chat ID:       {}", text(agent, "chatId")));
    io.log(&format!("  Status:        {}", text(agent, "status")));
    io.log(&format!(
        "  Budget:        ${} / ${} ({}%)",
        fixed(used_usd, 2),
        fixed(number_of(agent, "budgetCapUsd"), 2),
        fixed(pct * 100.0, 1)
    ));
    io.log(&format!(
        "  Memory:        {} entries",
        num(number_of(agent, "memoryEntryCount"))
    ));
    io.log(&format!("  Created:       {}", iso(created)?));
    io.log(&format!(
        "  Last Activity: {}",
        iso(number_of(agent, "lastActivity"))?
    ));
    io.log(&format!(
        "  Uptime:        {}",
        format_duration(sb_rt::date_now() - created)
    ));
    Ok(())
}

pub fn print_delegation_history(
    history: &[Value],
    kind: Option<&str>,
    json: bool,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    let filtered: Vec<&Value> = history
        .iter()
        .filter(|entry| match kind.filter(|k| !k.is_empty()) {
            Some(kind) => entry
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|t| t.to_string_lossy() == kind),
            None => true,
        })
        .collect();
    if json {
        return io.print_json(&Value::Array(filtered.into_iter().cloned().collect()));
    }
    if filtered.is_empty() {
        io.log("No delegation history found.");
        return Ok(());
    }
    io.log("Delegation History:");
    io.log(&row(&[
        ("ID", 6),
        ("Parent", 14),
        ("Type", 18),
        ("Tier", 10),
        ("Model", 28),
        ("Duration", 12),
        ("Cost", 10),
        ("Status", 12),
    ]));
    io.log(&"-".repeat(110));
    for entry in filtered {
        let duration = maybe_number(entry, "durationMs")
            .map_or_else(|| "-".to_owned(), |ms| format!("{}ms", num(ms)));
        let cost = maybe_number(entry, "costUsd")
            .map_or_else(|| "-".to_owned(), |usd| format!("${}", fixed(usd, 4)));
        let parent = format!("{}..", slice16(&text(entry, "parentAgentId"), 0, Some(12)));
        io.log(&row(&[
            (&num(number_of(entry, "id")), 6),
            (&parent, 14),
            (&text(entry, "type"), 18),
            (&text(entry, "tier"), 10),
            (&shortened(&text(entry, "model"), 24), 28),
            (&duration, 12),
            (&cost, 10),
            (&text(entry, "status"), 12),
        ]));
    }
    Ok(())
}

pub fn print_delegation_stats(stats: &[Value], io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    if stats.is_empty() {
        io.log("No delegation statistics available.");
        return Ok(());
    }
    io.log("Delegation Statistics:");
    io.log(&row(&[
        ("Type", 20),
        ("Count", 8),
        ("Avg Duration", 15),
        ("Avg Cost", 12),
        ("Success Rate", 14),
        ("Tier Breakdown", 30),
    ]));
    io.log(&"-".repeat(99));
    for entry in stats {
        let mut tiers = Vec::new();
        for (tier, count) in members(entry, "tierBreakdown")
            .into_iter()
            .flat_map(|o| o.iter())
        {
            tiers.push(format!("{}:{}", tier.to_string_lossy(), string_of(count)?));
        }
        io.log(&row(&[
            (&text(entry, "type"), 20),
            (&num(number_of(entry, "count")), 8),
            (
                &format!("{}ms", num(round(number_of(entry, "avgDurationMs")))),
                15,
            ),
            (
                &format!("${}", fixed(number_of(entry, "avgCostUsd"), 4)),
                12,
            ),
            (
                &format!("{}%", fixed(number_of(entry, "successRate") * 100.0, 1)),
                14,
            ),
            (&tiers.join(", "), 30),
        ]));
    }
    Ok(())
}

pub fn print_deployment_stats(stats: &Value, io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    io.log("Deployment Status:");
    io.log(&format!(
        "  Total deployments: {}",
        num(number_of(stats, "totalDeployments"))
    ));
    io.log(&format!(
        "  Successful: {}",
        num(number_of(stats, "successful"))
    ));
    io.log(&format!("  Failed: {}", num(number_of(stats, "failed"))));
    io.log(&format!(
        "  Circuit breaker: {}",
        text(stats, "circuitBreakerState")
    ));
    if let Some(last) = stats.get("lastDeployment").filter(|last| truthy(last)) {
        let at = iso_of(last.get("proposedAt"))?;
        let status = match last.get("status") {
            Some(status) => string_of(status)?,
            None => "undefined".to_owned(),
        };
        io.log(&format!("  Last deployment: {at} ({status})"));
    }
    Ok(())
}

pub fn print_deployment_history(history: &[Value], io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    if history.is_empty() {
        io.log("No deployment history.");
        return Ok(());
    }
    io.log("Deployment History:");
    io.log(&row(&[
        ("Timestamp", 25),
        ("Status", 20),
        ("Duration", 12),
        ("Approved By", 15),
    ]));
    io.log(&"-".repeat(72));
    for entry in history {
        let ts = iso(number_of(entry, "proposedAt"))?;
        let duration = maybe_number(entry, "duration")
            .map_or_else(|| "-".to_owned(), |ms| format!("{}ms", num(ms)));
        let by = maybe_text(entry, "approvedBy").unwrap_or_else(|| "-".to_owned());
        io.log(&row(&[
            (&ts, 25),
            (&text(entry, "status"), 20),
            (&duration, 12),
            (&by, 15),
        ]));
    }
    Ok(())
}

/// The `{ perTier, lifetimeSavings, totalRuns, totalCostUsd }` that `--json` prints.
pub fn consolidation_stats(data: &Value) -> Value {
    let member = |key: &str| data.get(key).cloned().unwrap_or(Value::Undefined);
    object_of([
        ("perTier", member("perTier")),
        ("lifetimeSavings", member("lifetimeSavings")),
        ("totalRuns", member("totalRuns")),
        ("totalCostUsd", member("totalCostUsd")),
    ])
}

/// `daemon status`, from a runtime that has the heartbeat.
pub fn print_daemon_status(status: &Value, base_url: &str, io: &mut Io<'_, '_>) {
    if status.get("configured") == Some(&Value::Bool(false)) {
        // The runtime answered, so it IS running, without the heartbeat.
        io.log(
            "Daemon: not enabled (Strada is running without daemon mode; start it with --daemon)",
        );
        io.log(&format!("Dashboard: {base_url}"));
        return;
    }
    io.log(&format!(
        "Daemon: {}",
        if is_true(status, "running") {
            "running"
        } else {
            "stopped"
        }
    ));
    io.log(&format!("Dashboard: {base_url}"));
    if let Some(interval) = maybe_number(status, "intervalMs") {
        io.log(&format!("Heartbeat interval: {}ms", num(interval)));
    }
    io.log("");

    let triggers = list(status, "triggers");
    if triggers.is_empty() {
        io.log("Triggers: none registered");
    } else {
        io.log("Triggers:");
        io.log(&row(&[
            ("Name", 25),
            ("Type", 10),
            ("State", 12),
            ("Circuit", 12),
            ("Next Run", 25),
        ]));
        io.log(&"-".repeat(84));
        for trigger in triggers {
            let circuit = maybe_text(trigger, "circuitState").unwrap_or_else(|| "-".to_owned());
            let next = maybe_text(trigger, "nextRun").unwrap_or_else(|| "N/A".to_owned());
            io.log(&row(&[
                (&text(trigger, "name"), 25),
                (&text(trigger, "type"), 10),
                (&text(trigger, "state"), 12),
                (&circuit, 12),
                (&next, 25),
            ]));
        }
    }
    io.log("");

    if let Some(budget) = status.get("budget") {
        // The API reports an absent limit as 0.
        let used = fixed(number_of(budget, "usedUsd"), 2);
        let limit = number_of(budget, "limitUsd");
        if limit > 0.0 {
            io.log(&format!(
                "Budget: ${used} / ${} ({}%)",
                fixed(limit, 2),
                fixed(number_of(budget, "pct") * 100.0, 1)
            ));
        } else {
            io.log(&format!("Budget: ${used} (no daily limit)"));
        }
    }
    io.log(&format!(
        "Pending approvals: {}",
        list(status, "approvalQueue").len()
    ));
}
