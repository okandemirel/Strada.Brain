//! `daemon/daemon-cli.test.ts`.

use sb_app::daemon::daemon_cli::DAEMON_COMMAND;
use sb_js::json::Value;

use crate::w10_cli1_cases::*;

pub const ID: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";
pub const AGENT: &str = "123e4567-e89b-42d3-a456-426614174000";
pub const JOB: &str = ID;
pub const OK: &str = r#"{"status":"done"}"#;

#[test]
fn adds_a_daemon_command_group() {
    assert_eq!(DAEMON_COMMAND.name, "daemon");
    assert!(!DAEMON_COMMAND.commands.is_empty());
}

const LIVE: &str = r#"{"running":true,"configured":true,"intervalMs":60000,"triggers":[{"name":"nightly-build","type":"cron","state":"active","circuitState":"OPEN","lastFired":null,"nextRun":"2026-03-09T00:00:00.000Z"},{"name":"health-check","type":"cron","state":"paused","circuitState":"CLOSED","lastFired":null,"nextRun":null}],"budget":{"usedUsd":3.42,"limitUsd":5,"pct":0.684},"approvalQueue":[{"id":"a1","toolName":"shell_exec","triggerName":"nightly-build","status":"pending","createdAt":1,"expiresAt":2}]}"#;

#[test]
fn status_formats_state_triggers_budget_and_pending_approvals() {
    let ran = daemon_ok(&["status"], "GET /api/daemon", LIVE);
    ran.clean();
    for part in [
        "running",
        "nightly-build",
        "health-check",
        "Budget: $3.42 / $5.00 (68.4%)",
        "Pending approvals: 1",
    ] {
        assert!(ran.stdout.contains(part), "{part}: {}", ran.stdout);
    }
}

#[test]
fn status_does_not_claim_not_running_with_no_way_to_the_daemon() {
    let ran = daemon_alone(&["status"]);
    assert!(!ran.both().to_lowercase().contains("not running"));
    assert!(ran.stderr.contains("Cannot read the daemon status"));
    assert_eq!(ran.code, 1.0);
}

#[test]
fn status_reads_the_dashboard_with_its_bearer_token() {
    let ran = daemon_with(
        &["status"],
        &[("GET /api/daemon", &[answer(200, LIVE)])],
        &[(
            "env",
            Value::from("WEBSOCKET_DASHBOARD_AUTH_TOKEN=s3cret\n"),
        )],
    );
    ran.clean();
    assert_eq!(ran.lines(), ["GET /api/daemon"]);
    assert_eq!(ran.requests[0].bearer.as_deref(), Some("Bearer s3cret"));
    for part in ["Daemon: running", "nightly-build", "OPEN"] {
        assert!(ran.stdout.contains(part), "{part}");
    }
}

#[test]
fn status_reports_a_runtime_without_daemon_mode_as_such() {
    let body = r#"{"running":false,"configured":false,"triggers":[],"budget":{"usedUsd":0,"limitUsd":0,"pct":0},"approvalQueue":[]}"#;
    let ran = daemon_ok(&["status"], "GET /api/daemon", body);
    assert!(ran.stdout.contains("Daemon: not enabled"));
    assert!(!ran.stdout.to_lowercase().contains("not running"));
}

#[test]
fn status_names_the_url_when_nothing_answers() {
    let ran = daemon_with(&["status"], &[], &[("dashboard", Value::from("closed"))]);
    assert!(
        ran.stderr
            .contains("could not reach the daemon dashboard at http://127.0.0.1:<port>"),
        "{}",
        ran.stderr
    );
    assert!(
        ran.stderr
            .contains("is Strada running with the dashboard enabled?")
    );
    assert!(!ran.both().to_lowercase().contains("not running"));
    assert_eq!(ran.code, 1.0);
}

#[test]
fn status_surfaces_an_auth_refusal() {
    let refusal = answer(401, r#"{"error":"Authentication required"}"#);
    let ran = daemon(&["status"], &[("GET /api/daemon", &[refusal])]);
    assert!(ran.stderr.contains("Authentication required"));
    assert!(ran.stderr.contains("WEBSOCKET_DASHBOARD_AUTH_TOKEN"));
    assert_eq!(ran.code, 1.0);
}

#[test]
fn status_reports_an_unusable_configuration() {
    let ran = daemon_alone(&["status"]);
    assert!(ran.stderr.contains("DASHBOARD_ENABLED"), "{}", ran.stderr);
    assert_eq!(ran.code, 1.0);
}

#[test]
fn a_command_with_no_way_to_the_runtime_says_it_cannot() {
    let start = format!("start agent '{AGENT}'");
    let stop = format!("stop agent '{AGENT}'");
    let cap = format!("set agent '{AGENT}' budget cap");
    let cases: [(&[&str], &str); 12] = [
        (
            &["trigger", "nightly-build"],
            "fire trigger 'nightly-build'",
        ),
        (
            &["reset", "nightly-build"],
            "reset the circuit breaker for 'nightly-build'",
        ),
        (&["budget", "reset"], "reset the daemon budget"),
        (&["digest"], "send the digest"),
        (
            &["notify", "--level", "high", "--message", "hi"],
            "send the notification",
        ),
        (
            &["delegation:tier", "code_review", "cheap"],
            "set the tier override",
        ),
        (&["agent", "stop", AGENT], &stop),
        (&["agent", "start", AGENT], &start),
        (&["agent", "budget", "set", AGENT, "2"], &cap),
        (&["memory:consolidate"], "run memory consolidation"),
        (
            &["memory:consolidation-undo", "log-1"],
            "undo consolidation 'log-1'",
        ),
        (&["deploy:check"], "run the readiness check"),
    ];
    for (argv, what) in cases {
        let mut full = vec!["daemon"];
        full.extend(argv);
        // A dashboard is configured and no runtime has published a credential.
        let ran = command(&full, &[("dashboard", routes(&[]))]);
        let wanted = format!(
            "Cannot {what}: no running Strada has published an operator credential at <credential>"
        );
        assert!(ran.stderr.contains(&wanted), "{argv:?}: {}", ran.stderr);
        assert!(!ran.both().to_lowercase().contains("daemon is not running"));
        assert_eq!(ran.code, 1.0, "{argv:?}");
    }
}

#[test]
fn trigger_names_the_task_it_submitted() {
    let ran = daemon_ok(
        &["trigger", "daily-report"],
        "POST /api/daemon/trigger",
        r#"{"trigger":"daily-report","status":"submitted","taskId":"task_9"}"#,
    );
    ran.clean();
    assert_eq!(
        ran.stdout,
        "Trigger 'daily-report' fired manually: task task_9 submitted"
    );
    assert_eq!(ran.bodies(), [r#"{"name":"daily-report"}"#]);
}

#[test]
fn trigger_says_its_action_is_waiting_for_approval() {
    let ran = daemon_ok(
        &["trigger", "deploy-readiness"],
        "POST /api/daemon/trigger",
        r#"{"trigger":"deploy-readiness","status":"approval"}"#,
    );
    assert_eq!(
        ran.stdout,
        "Trigger 'deploy-readiness' fired manually: its action is waiting for approval (pending approvals: strada daemon status)"
    );
}

#[test]
fn trigger_names_the_gate_that_refused_it() {
    let reason = "the daemon budget is exhausted ($5.10 of $5.00)";
    let said = format!("Trigger 'daily-report' did not fire: {reason}");
    let body = format!(
        r#"{{"trigger":"daily-report","status":"refused","gate":"budget_exceeded","reason":"{reason}","error":"{said}"}}"#
    );
    let ran = daemon(
        &["trigger", "daily-report"],
        &[("POST /api/daemon/trigger", &[answer(409, &body)])],
    );
    ran.refused(&said);
}

#[test]
fn trigger_errors_when_the_trigger_is_not_found() {
    let body = r#"{"trigger":"nonexistent","status":"not_found","error":"Trigger 'nonexistent' not found"}"#;
    let ran = daemon(
        &["trigger", "nonexistent"],
        &[("POST /api/daemon/trigger", &[answer(404, body)])],
    );
    ran.refused("Trigger 'nonexistent' not found");
}

#[test]
fn reset_resets_the_circuit_breaker_of_a_trigger() {
    let ran = daemon_ok(
        &["reset", "my-trigger"],
        "POST /api/daemon/circuit/reset",
        OK,
    );
    ran.clean();
    assert_eq!(
        ran.stdout,
        "Circuit breaker for 'my-trigger' reset to CLOSED"
    );
}

#[test]
fn audit_formats_recent_entries_as_a_table() {
    let body = r#"{"enabled":true,"entries":[{"id":1,"toolName":"file_write","decision":"approved","decidedBy":"dashboard","triggerName":"daily-report","timestamp":1709900000000},{"id":2,"toolName":"shell_exec","decision":"denied","decidedBy":"user","triggerName":"health-check","timestamp":1709900100000}]}"#;
    let ran = daemon_ok(&["audit"], "GET /api/daemon/audit?limit=20", body);
    ran.clean();
    for part in ["file_write", "approved", "shell_exec", "denied"] {
        assert!(ran.stdout.contains(part), "{part}: {}", ran.stdout);
    }
}

const CONFIG: &str = r#"{"config":{"daemon.heartbeat.intervalMs":45000,"daemon.heartbeat.heartbeatFile":"HEARTBEAT.md","daemon.heartbeat.idlePause":true,"daemon.security.approvalTimeoutMin":15,"daemon.security.autoApproveTools":["file_read"],"daemon.budget.dailyBudgetUsd":3,"daemon.budget.limitScope":"daemon","daemon.budget.warnPct":0.8,"daemon.backoff.baseCooldownMs":60000,"daemon.backoff.maxCooldownMs":3600000,"daemon.backoff.failureThreshold":3,"daemon.timezone":"Europe/Istanbul"}}"#;

#[test]
fn config_shows_all_daemon_settings() {
    let mock = CONFIG
        .replace(
            "\"daemon.heartbeat.intervalMs\":45000",
            "\"daemon.heartbeat.intervalMs\":60000",
        )
        .replace(
            "\"daemon.budget.dailyBudgetUsd\":3",
            "\"daemon.budget.dailyBudgetUsd\":5",
        )
        .replace("Europe/Istanbul", "UTC");
    let ran = daemon_ok(&["config"], "GET /api/config", &mock);
    for part in ["60000", "5", "UTC", "15"] {
        assert!(ran.stdout.contains(part), "{part}: {}", ran.stdout);
    }
}

#[test]
fn config_labels_auto_approve_tools_as_unenforced() {
    let ran = daemon_ok(&["config"], "GET /api/config", CONFIG);
    let row = ran
        .stdout
        .lines()
        .find(|line| line.contains("security.autoApproveTools"))
        .unwrap();
    assert!(
        row.contains("file_read") && row.contains("not enforced"),
        "{row}"
    );
}

#[test]
fn config_prints_the_running_daemons_settings() {
    let ran = daemon_ok(&["config"], "GET /api/config", CONFIG);
    ran.clean();
    assert_eq!(ran.lines(), ["GET /api/config"]);
    for part in [
        "45000",
        "file_read [not enforced]",
        "3 (daemon spend)",
        "Europe/Istanbul",
    ] {
        assert!(ran.stdout.contains(part), "{part}: {}", ran.stdout);
    }
}

#[test]
fn config_refuses_a_configuration_with_no_daemon_settings() {
    let ran = daemon_ok(&["config"], "GET /api/config", r#"{"config":{}}"#);
    assert!(ran.stderr.contains("reported no daemon configuration"));
    assert_eq!(ran.code, 1.0);
}

#[test]
fn budget_reset_resets_the_budget() {
    let ran = daemon_ok(&["budget", "reset"], "POST /api/daemon/budget/reset", OK);
    assert_eq!(ran.lines(), ["POST /api/daemon/budget/reset"]);
    assert_eq!(ran.stdout, "Budget counter reset");
}

#[test]
fn approve_and_deny_decide_the_pending_approval() {
    for (verb, done) in [("approve", "approved"), ("deny", "denied")] {
        let route = format!("POST /api/daemon/approvals/{ID}/{verb}");
        let ran = daemon_ok(&[verb, ID], &route, &format!(r#"{{"status":"{done}"}}"#));
        ran.clean();
        assert_eq!(ran.stdout, format!("Approval {ID} {done}."));
        assert_eq!(ran.lines(), [route.as_str()]);
    }
}

#[test]
fn approve_refuses_an_id_that_is_not_an_approval_id() {
    let ran = daemon(&["approve", "../../budget/reset"], &[]);
    ran.refused("Invalid approval ID format. Expected UUID.");
    assert!(ran.requests.is_empty());
}

#[test]
fn digest_sends_the_digest() {
    let ran = daemon_ok(
        &["digest"],
        "POST /api/daemon/digest/send",
        r#"{"status":"sent"}"#,
    );
    assert_eq!(ran.lines(), ["POST /api/daemon/digest/send"]);
    assert!(ran.stdout.to_lowercase().contains("digest sent"));
}

#[test]
fn digest_says_one_nobody_received_was_not_delivered() {
    let ran = daemon_ok(
        &["digest"],
        "POST /api/daemon/digest/send",
        r#"{"status":"not_delivered","reason":"no chat channel is configured"}"#,
    );
    ran.refused("Digest not delivered: no chat channel is configured");
}

#[test]
fn digest_dry_run_prints_it_and_sends_nothing() {
    let ran = daemon_ok(
        &["digest", "--dry-run"],
        "GET /api/daemon/digest/preview",
        r#"{"enabled":true,"markdown":"**3 tasks done, 1 error**"}"#,
    );
    assert_eq!(ran.lines(), ["GET /api/daemon/digest/preview"]);
    assert!(ran.stdout.contains("Preview") && ran.stdout.contains("3 tasks done"));
}

#[test]
fn notifications_shows_the_history_filtered_by_level() {
    let ran = daemon_ok(
        &["notifications", "--level", "high"],
        "GET /api/daemon/notifications?limit=20&level=high",
        r#"{"enabled":true,"entries":[{"id":1,"urgency":"high","title":"Budget exceeded","message":"Budget exhausted","deliveredTo":["chat"],"createdAt":1}]}"#,
    );
    ran.clean();
    assert!(ran.stdout.contains("Budget exceeded") && ran.stdout.contains("high"));
}

#[test]
fn notify_posts_the_level_and_the_message() {
    let ran = daemon_ok(
        &[
            "notify",
            "--level",
            "high",
            "--message",
            "test notification",
        ],
        "POST /api/daemon/notify",
        r#"{"status":"sent","level":"high","deliveredTo":["chat","dashboard"]}"#,
    );
    assert_eq!(
        ran.bodies(),
        [r#"{"level":"high","message":"test notification"}"#]
    );
    assert_eq!(
        ran.stdout,
        "Notification sent (level: high) to: chat, dashboard"
    );
}

#[test]
fn notify_says_one_that_went_nowhere_was_not_delivered() {
    let ran = daemon_ok(
        &["notify", "--level", "medium", "--message", "m"],
        "POST /api/daemon/notify",
        r#"{"status":"not_delivered","level":"medium","deliveredTo":[],"missed":"buffered for quiet hours; it goes out when they end"}"#,
    );
    ran.refused(
        "Notification not delivered (level: medium): buffered for quiet hours; it goes out when they end",
    );
}

const DECAY: &str = r#"{"decay":{"enabled":true,"tiers":{"working":{"entries":42,"avgScore":0.65,"atFloor":3,"lambda":0.1},"ephemeral":{"entries":128,"avgScore":0.72,"atFloor":8,"lambda":0.05},"persistent":{"entries":512,"avgScore":0.84,"atFloor":12,"lambda":0.01}},"exemptDomains":["instinct","analysis-cache"],"totalExempt":15},"pruning":{"retentionDays":30,"lastPrunedCount":0}}"#;

#[test]
fn decay_status_prints_a_table_of_the_tiers() {
    let ran = daemon_ok(&["memory:decay-status"], "GET /api/maintenance", DECAY);
    for part in [
        "Memory Decay Status",
        "Working",
        "42",
        "0.65",
        "Ephemeral",
        "128",
        "Persistent",
        "512",
        "0.01",
        "instinct",
        "15 entries",
    ] {
        assert!(ran.stdout.contains(part), "{part}: {}", ran.stdout);
    }
}

#[test]
fn decay_status_prints_json_when_asked() {
    let ran = daemon_ok(
        &["memory:decay-status", "--json"],
        "GET /api/maintenance",
        DECAY,
    );
    let parsed = json(&ran.stdout);
    let tier = |name: &str| parsed.get("tiers").unwrap().get(name).unwrap().clone();
    assert_eq!(parsed.get("enabled"), Some(&Value::Bool(true)));
    assert_eq!(
        tier("working").get("entries").and_then(Value::as_number),
        Some(42.0)
    );
    assert_eq!(
        tier("persistent").get("lambda").and_then(Value::as_number),
        Some(0.01)
    );
    assert_eq!(
        parsed.get("exemptDomains"),
        Some(&words(&["instinct", "analysis-cache"]))
    );
}

#[test]
fn decay_status_says_when_decay_is_off() {
    let body = DECAY.replacen(r#""enabled":true"#, r#""enabled":false"#, 1);
    let ran = daemon_ok(&["memory:decay-status"], "GET /api/maintenance", &body);
    // The route cannot tell a disabled decay from a backend that reports none, and says so.
    assert!(
        ran.stdout
            .contains("Memory decay is not active in the running Strada")
    );
    assert!(ran.stdout.contains("MEMORY_DECAY_ENABLED=false"));
}

#[test]
fn decay_status_with_no_dashboard_says_it_cannot_read_it() {
    let ran = daemon_alone(&["memory:decay-status"]);
    assert!(ran.stderr.contains("Cannot read the memory decay status"));
    assert!(!ran.both().to_lowercase().contains("not running"));
    assert_eq!(ran.code, 1.0);
}

const CHAINS: &str = r#"{"chains":[{"name":"read_then_write","steps":2,"rollbackCapable":true,"parallelCapable":false,"successRate":0.95,"occurrences":10,"lastRun":null}],"config":{"rollbackEnabled":true,"parallelEnabled":false,"maxParallelBranches":4,"compensationTimeoutMs":30000}}"#;

#[test]
fn chain_status_says_when_there_are_no_chains() {
    let body = r#"{"chains":[],"config":{"rollbackEnabled":true,"parallelEnabled":false,"maxParallelBranches":4,"compensationTimeoutMs":30000}}"#;
    let ran = daemon_ok(&["chain:status"], "GET /api/chain-resilience", body);
    assert!(ran.stdout.contains("No active tool chains"));
}

#[test]
fn chain_status_shows_a_table_of_the_chains() {
    let ran = daemon_ok(&["chain:status"], "GET /api/chain-resilience", CHAINS);
    for part in [
        "Tool Chain Resilience Status",
        "read_then_write",
        "Yes",
        "No",
        "95.0%",
        "10",
        "Rollback: enabled",
        "Parallel: disabled",
        "Max Branches: 4",
        "Timeout: 30000ms",
    ] {
        assert!(ran.stdout.contains(part), "{part}: {}", ran.stdout);
    }
}

#[test]
fn chain_status_prints_json_when_asked() {
    let ran = daemon_ok(
        &["chain:status", "--json"],
        "GET /api/chain-resilience",
        CHAINS,
    );
    let parsed = json(&ran.stdout);
    let chains = parsed.get("chains").and_then(Value::as_array).unwrap();
    assert_eq!(chains.len(), 1);
    assert_eq!(chains[0].get("name"), Some(&Value::from("read_then_write")));
    assert_eq!(chains[0].get("rollbackCapable"), Some(&Value::Bool(true)));
    assert_eq!(chains[0].get("parallelCapable"), Some(&Value::Bool(false)));
    assert!(parsed.get("config").is_some());
}

#[test]
fn chain_status_with_no_dashboard_says_it_cannot_read_it() {
    let ran = daemon_alone(&["chain:status"]);
    assert!(ran.stderr.contains("Cannot read the tool chain status"));
    assert!(!ran.both().to_lowercase().contains("not running"));
    assert_eq!(ran.code, 1.0);
}

fn agents() -> String {
    format!(
        r#"{{"enabled":true,"activeCount":1,"agents":[{{"id":"{AGENT}","key":"web:chat-12345678","channelType":"web","chatId":"chat-12345678","status":"active","createdAt":{{NOW-0.001d}},"lastActivity":{{NOW-0d}},"budgetCapUsd":4,"memoryEntryCount":7,"budgetUsed":1}}],"globalBudget":{{"usedUsd":1,"pct":0.1}}}}"#
    )
}

/// `agents()` with the times of its setup filled in.
fn agents_now() -> String {
    let now = sb_rt::date_now();
    agents()
        .replace(
            "{NOW-0.001d}",
            &sb_js::number::number_to_string(now - 90_000.0),
        )
        .replace("{NOW-0d}", &sb_js::number::number_to_string(now))
}

#[test]
fn agent_list_and_status_read_the_agents() {
    let body = agents_now();
    let run = |argv: &[&str]| {
        let ran = daemon_ok(argv, "GET /api/agents", &body);
        assert_eq!(ran.lines(), ["GET /api/agents"]);
        ran
    };

    let list = run(&["agent", "list"]);
    list.clean();
    assert!(list.stdout.contains(AGENT) && list.stdout.contains("$1.00 / $4.00 (25%)"));

    let status = run(&["agent", "status", AGENT]);
    for part in [
        format!("Agent: {AGENT}"),
        "Budget:        $1.00 / $4.00 (25.0%)".to_owned(),
        "Memory:        7 entries".to_owned(),
    ] {
        assert!(status.stdout.contains(&part), "{part}: {}", status.stdout);
    }

    let missing = run(&["agent", "status", "00000000-0000-4000-8000-000000000000"]);
    assert!(missing.stderr.contains("not found"));
    assert_eq!(missing.code, 1.0);
}

#[test]
fn agent_list_says_multi_agent_mode_is_off() {
    let ran = daemon_ok(
        &["agent", "list"],
        "GET /api/agents",
        r#"{"enabled":false}"#,
    );
    assert!(
        ran.stderr
            .contains("Multi-agent mode is not enabled in the running Strada")
    );
    assert!(!ran.both().to_lowercase().contains("not running"));
    assert_eq!(ran.code, 1.0);
}

const DELEGATIONS: &str = r#"{"enabled":true,"active":[{"subAgentId":"sub-1","type":"code_review","startedAt":1,"elapsedMs":125000}],"history":[{"id":7,"parentAgentId":"parent-agent-0001","subAgentId":"sub-1","type":"code_review","model":"claude-haiku","tier":"cheap","depth":1,"durationMs":1500,"costUsd":0.0123,"status":"completed","startedAt":1},{"id":8,"parentAgentId":"parent-agent-0002","subAgentId":"sub-2","type":"analysis","model":"gpt-mini","tier":"cheap","depth":1,"status":"running","startedAt":2}],"stats":[{"type":"code_review","count":3,"avgDurationMs":1500.4,"avgCostUsd":0.01,"successRate":0.5,"tierBreakdown":{"cheap":3}}]}"#;

#[test]
fn delegation_history_stats_and_watch_read_the_delegations() {
    let run = |argv: &[&str]| {
        let ran = daemon_ok(argv, "GET /api/delegations", DELEGATIONS);
        ran.clean();
        assert_eq!(ran.lines(), ["GET /api/delegations"]);
        ran.stdout
    };
    let history = run(&["delegation:history", "--type", "code_review"]);
    assert!(history.contains("claude-haiku") && history.contains("$0.0123"));
    assert!(!history.contains("gpt-mini"));
    let stats = run(&["delegation:stats"]);
    assert!(stats.contains("code_review") && stats.contains("50.0%") && stats.contains("cheap:3"));
    let watch = run(&["delegation:watch"]);
    assert!(
        watch.contains("sub-1") && watch.contains("2m 5s"),
        "{watch}"
    );
}

#[test]
fn delegation_history_says_when_delegation_is_off() {
    let ran = daemon_ok(
        &["delegation:history"],
        "GET /api/delegations",
        r#"{"enabled":false}"#,
    );
    assert!(
        ran.stdout
            .contains("Task delegation is not enabled in the running Strada")
    );
}

#[test]
fn deploy_status_and_history_read_the_deployments() {
    let body = r#"{"enabled":true,"stats":{"totalDeployments":4,"successful":3,"failed":1,"circuitBreakerState":"CLOSED"},"history":[{"id":"d1","proposedAt":1788220800000,"status":"succeeded","duration":1200,"approvedBy":"okan"},{"id":"d2","proposedAt":1788307200000,"status":"failed"}]}"#;
    let status = daemon_ok(&["deploy:status"], "GET /api/deployment", body);
    assert!(
        status.stdout.contains("Total deployments: 4"),
        "{}",
        status.stdout
    );
    assert!(status.stdout.contains("Circuit breaker: CLOSED"));
    let history = daemon_ok(
        &["deploy:history", "--limit", "1"],
        "GET /api/deployment",
        body,
    );
    assert!(history.stdout.contains("2026-09-01T00:00:00.000Z") && history.stdout.contains("okan"));
    assert!(!history.stdout.contains("2026-09-02"));
}

#[test]
fn chain_status_reads_the_dashboard() {
    let ran = daemon_ok(
        &["chain:status"],
        "GET /api/chain-resilience",
        r#"{"chains":[{"name":"build_then_test","steps":3,"rollbackCapable":true,"parallelCapable":false,"successRate":0.9,"occurrences":12,"lastRun":null}],"config":{"rollbackEnabled":true,"parallelEnabled":false,"maxParallelBranches":4,"compensationTimeoutMs":30000}}"#,
    );
    ran.clean();
    for part in [
        "build_then_test",
        "90.0%",
        "Rollback: enabled | Parallel: disabled | Max Branches: 4 | Timeout: 30000ms",
    ] {
        assert!(ran.stdout.contains(part), "{part}: {}", ran.stdout);
    }
}

#[test]
fn decay_and_consolidation_status_read_their_endpoints() {
    let decay = daemon_ok(
        &["memory:decay-status"],
        "GET /api/maintenance",
        r#"{"decay":{"enabled":true,"tiers":{"working":{"entries":42,"avgScore":0.71,"atFloor":3,"lambda":0.1}},"exemptDomains":["instinct"],"totalExempt":5},"pruning":{"retentionDays":30,"lastPrunedCount":0}}"#,
    );
    for part in ["Working", "0.71", "Exempt domains: instinct (5 entries)"] {
        assert!(decay.stdout.contains(part), "{part}: {}", decay.stdout);
    }
    let status = daemon_ok(
        &["memory:consolidation-status", "--json"],
        "GET /api/consolidation",
        r#"{"enabled":true,"perTier":{"working":{"clustered":2,"pending":1,"total":10}},"lifetimeSavings":6,"totalRuns":2,"totalCostUsd":0.05}"#,
    );
    let wanted = r#"{"perTier":{"working":{"clustered":2,"pending":1,"total":10}},"lifetimeSavings":6,"totalRuns":2,"totalCostUsd":0.05}"#;
    assert_eq!(json(&status.stdout), json(wanted));
}

#[test]
fn a_read_names_the_dashboard_it_could_not_reach() {
    let ran = daemon_with(
        &["agent", "list"],
        &[],
        &[("dashboard", Value::from("closed"))],
    );
    assert!(
        ran.stderr.contains(
            "Cannot read the agent sessions: could not reach the daemon dashboard at http://127.0.0.1:"
        ),
        "{}",
        ran.stderr
    );
    assert!(!ran.both().to_lowercase().contains("not running"));
    assert_eq!(ran.code, 1.0);
}

#[test]
fn a_read_surfaces_an_auth_refusal() {
    let refusal = answer(401, r#"{"error":"Authentication required"}"#);
    let ran = daemon(&["deploy:status"], &[("GET /api/deployment", &[refusal])]);
    assert!(ran.stderr.contains("Authentication required"));
    assert_eq!(ran.code, 1.0);
}
