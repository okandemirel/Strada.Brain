//! `daemon/daemon-cli.test.ts`: the commands that change something in the running Strada, and
//! its jobs.

use sb_js::json::Value;

use crate::daemon::{AGENT, ID, JOB, OK};
use crate::w10_cli1_cases::*;

fn operator() -> String {
    "t".repeat(43)
}

#[test]
fn trigger_and_reset_post_the_name_with_the_operator_token() {
    let fired = daemon_ok(
        &["trigger", "nightly-build"],
        "POST /api/daemon/trigger",
        r#"{"trigger":"nightly-build","status":"submitted","taskId":"task_7"}"#,
    );
    fired.clean();
    assert_eq!(
        fired.stdout,
        "Trigger 'nightly-build' fired manually: task task_7 submitted"
    );
    let reset = daemon_ok(
        &["reset", "nightly-build"],
        "POST /api/daemon/circuit/reset",
        OK,
    );
    assert_eq!(
        reset.stdout,
        "Circuit breaker for 'nightly-build' reset to CLOSED"
    );
    for (ran, line) in [
        (&fired, "POST /api/daemon/trigger"),
        (&reset, "POST /api/daemon/circuit/reset"),
    ] {
        assert_eq!(ran.lines(), [line]);
        let asked = &ran.requests[0];
        assert_eq!(asked.operator.as_deref(), Some(operator().as_str()));
        assert_eq!(asked.content_type.as_deref(), Some("application/json"));
        assert_eq!(asked.body, r#"{"name":"nightly-build"}"#);
    }
}

#[test]
fn trigger_prints_a_refusal_and_an_unknown_name_as_given() {
    let reason = "the daemon budget is exhausted ($5.10 of $5.00)";
    let said = format!("Trigger 'nightly-build' did not fire: {reason}");
    let refusal = format!(
        r#"{{"trigger":"nightly-build","status":"refused","gate":"budget_exceeded","reason":"{reason}","error":"{said}"}}"#
    );
    daemon(
        &["trigger", "nightly-build"],
        &[("POST /api/daemon/trigger", &[answer(409, &refusal)])],
    )
    .refused(&said);
    let missing = r#"{"trigger":"nope","status":"not_found","error":"Trigger 'nope' not found"}"#;
    daemon(
        &["trigger", "nope"],
        &[("POST /api/daemon/trigger", &[answer(404, missing)])],
    )
    .refused("Trigger 'nope' not found");
}

#[test]
fn approve_and_deny_post_to_the_approvals_route() {
    let upper = ID.to_uppercase();
    for (argv, verb, done) in [
        (["approve", upper.as_str()], "approve", "approved"),
        (["deny", ID], "deny", "denied"),
    ] {
        let route = format!("POST /api/daemon/approvals/{ID}/{verb}");
        let ran = daemon_ok(&argv, &route, &format!(r#"{{"status":"{done}"}}"#));
        ran.clean();
        assert_eq!(ran.stdout, format!("Approval {ID} {done}."));
        assert_eq!(ran.lines(), [route.as_str()]);
        assert_eq!(
            ran.requests[0].operator.as_deref(),
            Some(operator().as_str())
        );
        assert_eq!(ran.requests[0].body, "{}");
    }
    let route = format!("POST /api/daemon/approvals/{ID}/approve");
    let late = answer(
        409,
        r#"{"error":"Approval is expired, not pending — approve not applied"}"#,
    );
    daemon(&["approve", ID], &[(route.as_str(), &[late])]).refused(&format!(
        "Cannot approve {ID}: the dashboard at http://127.0.0.1:<port> refused {route}: Approval is expired, not pending — approve not applied"
    ));
}

#[test]
fn budget_reset_and_digest_post_an_empty_object_with_both_tokens() {
    let bearer = [(
        "env",
        Value::from("WEBSOCKET_DASHBOARD_AUTH_TOKEN=bearer-1\n"),
    )];
    let run = |argv: &[&str], route: &str, body: &str| {
        let ran = daemon_with(argv, &[(route, &[answer(200, body)])], &bearer);
        assert_eq!(ran.lines(), [route]);
        assert_eq!(ran.requests[0].body, "{}");
        assert_eq!(ran.requests[0].bearer.as_deref(), Some("Bearer bearer-1"));
        ran
    };
    assert_eq!(
        run(&["budget", "reset"], "POST /api/daemon/budget/reset", OK).stdout,
        "Budget counter reset"
    );
    let route = "POST /api/daemon/digest/send";
    assert_eq!(
        run(&["digest"], route, r#"{"status":"sent"}"#).stdout,
        "Digest sent to active channel"
    );
    run(
        &["digest"],
        route,
        r#"{"status":"not_delivered","reason":"no chat is bound yet"}"#,
    )
    .refused("Digest not delivered: no chat is bound yet");
}

#[test]
fn notify_checks_the_level_before_posting_it() {
    let bad = daemon(&["notify", "--level", "loud", "--message", "hi"], &[]);
    assert!(bad.stderr.contains("Invalid level: loud"));
    assert_eq!(bad.code, 1.0);
    assert!(bad.requests.is_empty());

    let argv = ["notify", "--level", "high", "--message", "disk almost full"];
    let route = "POST /api/daemon/notify";
    let sent = daemon_ok(
        &argv,
        route,
        r#"{"status":"sent","level":"high","deliveredTo":["chat","dashboard"]}"#,
    );
    assert_eq!(
        sent.stdout,
        "Notification sent (level: high) to: chat, dashboard"
    );
    assert_eq!(sent.lines(), [route]);
    assert_eq!(
        sent.bodies(),
        [r#"{"level":"high","message":"disk almost full"}"#]
    );
    let older = daemon_ok(&argv, route, r#"{"status":"sent","level":"high"}"#);
    assert_eq!(
        older.stdout,
        "Notification accepted by the running Strada (level: high); it did not say where it went"
    );
}

#[test]
fn agent_stop_start_and_budget_set_post_to_the_agents_route() {
    let run = |argv: &[&str], tail: &str, body: &str, said: &str| {
        let route = format!("POST /api/agents/{AGENT}/{tail}");
        let ran = daemon_ok(argv, &route, OK);
        assert_eq!(ran.stdout, said);
        assert_eq!(ran.lines(), [route.as_str()]);
        assert_eq!(ran.bodies(), [body]);
    };
    run(
        &["agent", "stop", AGENT, "--force"],
        "stop",
        r#"{"force":true}"#,
        &format!("Agent '{AGENT}' stopped (force)."),
    );
    run(
        &["agent", "stop", AGENT],
        "stop",
        "{}",
        &format!("Agent '{AGENT}' stopped."),
    );
    run(
        &["agent", "start", AGENT],
        "start",
        "{}",
        &format!("Agent '{AGENT}' started."),
    );
    run(
        &["agent", "budget", "set", AGENT, "2.5"],
        "budget",
        r#"{"usd":2.5}"#,
        &format!("Agent '{AGENT}' budget cap set to $2.50."),
    );
    let bad = daemon(&["agent", "budget", "set", AGENT, "0"], &[]);
    assert!(bad.stderr.contains("Invalid amount"));
    assert_eq!(bad.code, 1.0);
    assert!(bad.requests.is_empty());
}

#[test]
fn delegation_tier_checks_the_tier_before_posting_it() {
    let bad = daemon(&["delegation:tier", "code_review", "gold"], &[]);
    assert!(bad.stderr.contains("Invalid tier: gold"));
    assert!(bad.requests.is_empty());
    let set = daemon_ok(
        &["delegation:tier", "code_review", "cheap"],
        "POST /api/delegations/tier",
        OK,
    );
    assert_eq!(
        set.stdout,
        "Tier override set: code_review -> cheap (immediate effect, no restart needed)"
    );
    assert_eq!(set.bodies(), [r#"{"type":"code_review","tier":"cheap"}"#]);
}

fn job(kind: &str, state: &str, more: &str) -> String {
    answer(
        200,
        &format!(r#"{{"id":"{JOB}","kind":"{kind}","state":"{state}","startedAt":0{more}}}"#),
    )
}

fn started() -> String {
    answer(202, &format!(r#"{{"jobId":"{JOB}"}}"#))
}

#[test]
fn consolidate_polls_its_job_and_undo_surfaces_the_refusal() {
    let looked = format!("GET /api/daemon/jobs/{JOB}");
    let running = job("memory:consolidate", "running", "");
    let done = job(
        "memory:consolidate",
        "done",
        r#","finishedAt":2,"result":{"status":"completed","processed":3,"remaining":1,"clustersFound":4,"costUsd":0.0123}"#,
    );
    let ran = daemon_with(
        &["memory:consolidate", "--force"],
        &[
            ("POST /api/consolidation/run", &[started()]),
            (&looked, &[running.clone(), running, done]),
        ],
        &[(
            "env",
            Value::from("WEBSOCKET_DASHBOARD_AUTH_TOKEN=bearer-1\n"),
        )],
    );
    assert_eq!(ran.code, 0.0);
    assert_eq!(
        ran.stdout.split('\n').collect::<Vec<_>>(),
        [
            "Running consolidation (forced)...",
            "Status: completed",
            "Processed: 3 clusters",
            "Remaining: 1",
            "Clusters found: 4",
            "Cost: $0.0123",
        ]
    );
    // One progress line, on stderr's stream, naming the job.
    assert_eq!(ran.stderr, "");
    assert_eq!(
        ran.progress,
        [format!(
            "Waiting for job {JOB} in the running Strada (Ctrl-C stops waiting, not the job)...\n"
        )]
    );
    let polls: Vec<_> = ran.requests.iter().filter(|r| r.line == looked).collect();
    assert_eq!(polls.len(), 3);
    for poll in polls {
        assert_eq!(poll.operator, None);
        assert_eq!(poll.bearer.as_deref(), Some("Bearer bearer-1"));
    }

    let refusal = answer(
        409,
        r#"{"error":"Failed to undo: Consolidation log entry not found: log-9"}"#,
    );
    let undo = daemon(
        &["memory:consolidation-undo", "log-9"],
        &[("POST /api/consolidation/undo", &[refusal])],
    );
    assert_eq!(
        undo.stderr,
        "Cannot undo consolidation 'log-9': the dashboard at http://127.0.0.1:<port> refused POST /api/consolidation/undo: Failed to undo: Consolidation log entry not found: log-9"
    );
    assert_eq!(undo.code, 1.0);
}

#[test]
fn deploy_check_asks_for_a_proposal_only_with_execute_and_force() {
    let ready = r#""ready":true,"testPassed":true,"gitClean":true,"branchMatch":true,"timestamp":1,"cached":false,"proposed":true"#;
    let looked = format!("GET /api/daemon/jobs/{JOB}");
    let run = |argv: &[&str]| {
        daemon(
            argv,
            &[
                ("POST /api/deployment/check", &[started()]),
                (
                    &looked,
                    &[job(
                        "deploy:check",
                        "done",
                        &format!(r#","finishedAt":2,"result":{{{ready}}}"#),
                    )],
                ),
            ],
        )
    };
    let check = run(&["deploy:check"]);
    assert!(check.stdout.contains("Ready: YES") && !check.stdout.contains("propos"));
    assert_eq!(check.requests[0].body, "{}");
    let unconfirmed = run(&["deploy:check", "--execute"]);
    assert!(
        unconfirmed
            .stdout
            .contains("Use --force to propose deployment without interactive confirmation.")
    );
    assert_eq!(unconfirmed.requests[0].body, "{}");
    let proposed = run(&["deploy:check", "--execute", "--force"]);
    assert!(
        proposed
            .stdout
            .contains("Deployment proposed via approval queue.")
    );
    assert_eq!(proposed.requests[0].body, r#"{"propose":true}"#);
}

#[test]
fn a_job_that_fails_in_the_runtime_is_reported_with_its_error() {
    let looked = format!("GET /api/daemon/jobs/{JOB}");
    let failed = job(
        "memory:consolidate",
        "failed",
        r#","finishedAt":2,"error":"LLM provider unavailable""#,
    );
    let ran = daemon(
        &["memory:consolidate"],
        &[
            ("POST /api/consolidation/run", &[started()]),
            (&looked, &[failed]),
        ],
    );
    assert_eq!(
        ran.stdout,
        "Running consolidation (use --force to bypass idle check)..."
    );
    assert_eq!(
        ran.stderr,
        "Cannot run memory consolidation: it failed in the running Strada: LLM provider unavailable"
    );
    assert_eq!(ran.code, 1.0);
}

#[test]
fn a_second_start_names_the_running_job() {
    let busy = answer(
        409,
        &format!(
            r#"{{"error":"A memory:consolidate job is already running: {JOB}","jobId":"{JOB}"}}"#
        ),
    );
    let ran = daemon(
        &["memory:consolidate"],
        &[("POST /api/consolidation/run", &[busy])],
    );
    let refused = format!(
        "Cannot run memory consolidation: the dashboard at http://127.0.0.1:<port> refused POST /api/consolidation/run: A memory:consolidate job is already running: {JOB}"
    );
    let follow = format!("Follow that job with `strada daemon job {JOB}`.");
    assert_eq!(
        ran.stderr.split('\n').collect::<Vec<_>>(),
        [refused, follow]
    );
    assert_eq!(ran.code, 1.0);
    assert_eq!(ran.lines(), ["POST /api/consolidation/run"]);
}

#[test]
fn ctrl_c_stops_the_waiting_not_the_job() {
    let looked = format!("GET /api/daemon/jobs/{JOB}");
    let ran = daemon_with(
        &["memory:consolidate"],
        &[
            ("POST /api/consolidation/run", &[started()]),
            (&looked, &[job("memory:consolidate", "running", "")]),
        ],
        // A terminal: the indicator is one line, rewritten in place.
        &[
            ("interruptAfterLooks", Value::from(2.0)),
            ("progressTty", Value::Bool(true)),
        ],
    );
    assert_eq!(
        ran.stdout,
        "Running consolidation (use --force to bypass idle check)..."
    );
    assert_eq!(ran.code, 130.0);
    let said = format!(
        "Stopped waiting. Job {JOB} keeps running in Strada; see how it ends with `strada daemon job {JOB}`."
    );
    assert_eq!(ran.stderr, said);
    assert_eq!(ran.disposed, 1.0);
    let (cleared, ticks) = ran.progress.split_last().unwrap();
    assert!(!ticks.is_empty(), "{:?}", ran.progress);
    for tick in ticks {
        assert!(tick.starts_with('\r') && !tick.contains('\n'), "{tick:?}");
        assert!(tick.contains(&format!("Waiting for job {JOB}")), "{tick:?}");
    }
    // The line is cleared before the message.
    assert_eq!(cleared, "\r\u{1b}[K");
}

#[test]
fn job_reads_one_job_and_prints_the_result_as_its_command_does() {
    let route = format!("GET /api/daemon/jobs/{JOB}");
    let run = |answered: String| daemon(&["job", JOB], &[(&route, &[answered])]);
    let running = run(answer(
        200,
        &format!(
            r#"{{"id":"{JOB}","kind":"memory:consolidate","state":"running","startedAt":1790416800000}}"#
        ),
    ));
    assert_eq!(
        running.stdout,
        format!("Job {JOB} (memory:consolidate): running since 2026-09-26T10:00:00.000Z")
    );
    let done = run(job(
        "memory:consolidate",
        "done",
        r#","finishedAt":125000,"result":{"status":"completed","processed":1,"remaining":0,"clustersFound":1,"costUsd":0.001}"#,
    ));
    done.clean();
    assert_eq!(
        done.stdout.split('\n').collect::<Vec<_>>(),
        [
            format!("Job {JOB} (memory:consolidate): done in 2m 5s").as_str(),
            "Status: completed",
            "Processed: 1 clusters",
            "Remaining: 0",
            "Clusters found: 1",
            "Cost: $0.0010",
        ]
    );
    run(job(
        "deploy:check",
        "failed",
        r#","finishedAt":3000,"error":"test command timed out""#,
    ))
    .refused(&format!(
        "Job {JOB} (deploy:check): failed after 3s: test command timed out"
    ));
    let gone = run(answer(
        404,
        r#"{"error":"No such job: this run of Strada never started it, or it finished more than an hour ago"}"#,
    ));
    assert!(gone.stderr.contains("No such job"));
    assert_eq!(gone.code, 1.0);
    daemon(&["job", "not-a-uuid"], &[]).refused("Invalid job ID format. Expected UUID.");
}

#[test]
fn deploy_check_reports_deployment_that_is_off() {
    let ran = daemon_ok(
        &["deploy:check"],
        "POST /api/deployment/check",
        r#"{"enabled":false}"#,
    );
    assert!(
        ran.stdout
            .contains("Deployment is not active in the running Strada")
    );
}

#[test]
fn a_refused_operator_token_names_the_credential_file() {
    let refusal = answer(403, r#"{"error":"Trusted same-origin request required"}"#);
    let ran = daemon(
        &["budget", "reset"],
        &[("POST /api/daemon/budget/reset", &[refusal])],
    );
    assert!(ran.stderr.contains(
        "Cannot reset the daemon budget: the dashboard at http://127.0.0.1:<port> refused POST /api/daemon/budget/reset"
    ));
    assert!(
        ran.stderr
            .contains("the operator credential in <credential> was not accepted")
    );
    assert_eq!((ran.stdout.as_str(), ran.code), ("", 1.0));
}

#[test]
fn an_unreachable_dashboard_is_named() {
    let ran = daemon_with(
        &["trigger", "nightly-build"],
        &[],
        &[("dashboard", Value::from("closed"))],
    );
    assert!(
        ran.stderr.contains(
            "Cannot fire trigger 'nightly-build': could not reach the dashboard at http://127.0.0.1:<port> named in <credential>"
        ),
        "{}",
        ran.stderr
    );
    assert!(!ran.both().to_lowercase().contains("not running"));
    assert_eq!(ran.code, 1.0);
}

#[test]
fn a_runtime_that_cannot_do_it_says_why() {
    let route = format!("POST /api/agents/{AGENT}/start");
    let off = answer(
        503,
        r#"{"error":"Multi-agent mode is not enabled in the running Strada"}"#,
    );
    let ran = daemon(&["agent", "start", AGENT], &[(&route, &[off])]);
    assert!(
        ran.stderr
            .contains("Multi-agent mode is not enabled in the running Strada")
    );
    assert_eq!(ran.code, 1.0);
}

#[test]
fn with_no_credential_file_names_the_file_and_what_that_can_mean() {
    let ran = command(
        &["daemon", "budget", "reset"],
        &[("dashboard", routes(&[]))],
    );
    assert!(ran.stderr.contains(
        "Cannot reset the daemon budget: no running Strada has published an operator credential at <credential>"
    ));
    assert!(
        ran.stderr
            .contains("runs as another OS user, or uses a different config root")
    );
    assert_eq!((ran.stdout.as_str(), ran.code), ("", 1.0));
}

#[test]
fn audit_notifications_preview_and_consolidation_preview_read_their_endpoints() {
    let bearer = [(
        "env",
        Value::from("WEBSOCKET_DASHBOARD_AUTH_TOKEN=bearer-2\n"),
    )];
    let run = |argv: &[&str], route: &str, body: &str| {
        let ran = daemon_with(argv, &[(route, &[answer(200, body)])], &bearer);
        ran.clean();
        assert_eq!(ran.lines(), [route]);
        assert_eq!(ran.requests[0].operator, None);
        assert_eq!(ran.requests[0].bearer.as_deref(), Some("Bearer bearer-2"));
        ran.stdout
    };
    let audit = run(
        &["audit"],
        "GET /api/daemon/audit?limit=20",
        r#"{"enabled":true,"entries":[{"id":1,"toolName":"shell_exec","decision":"approved","decidedBy":"owner","timestamp":1788220800000}]}"#,
    );
    assert!(audit.contains("shell_exec") && audit.contains("2026-09-01T00:00:00.000Z"));
    let notifications = run(
        &["notifications", "--level", "high", "--limit", "5"],
        "GET /api/daemon/notifications?limit=5&level=high",
        r#"{"enabled":true,"entries":[{"id":2,"urgency":"high","title":"Budget exceeded","message":"m","deliveredTo":["chat"],"createdAt":1}]}"#,
    );
    assert!(notifications.contains("Budget exceeded"));
    let preview = run(
        &["digest", "--dry-run"],
        "GET /api/daemon/digest/preview",
        r#"{"enabled":true,"markdown":"**3 tasks done**"}"#,
    );
    assert_eq!(
        preview.split('\n').collect::<Vec<_>>(),
        [
            "--- Digest Preview (dry-run) ---",
            "**3 tasks done**",
            "--- End Preview ---"
        ]
    );
    let clusters = run(
        &["memory:consolidation-preview"],
        "GET /api/consolidation/preview",
        r#"{"enabled":true,"clusters":[{"seedId":"seed-1","memberIds":["a","b"],"avgSimilarity":0.9123,"tier":"working"}],"estimatedCostPerCluster":0.01,"totalEstimatedCost":0.01}"#,
    );
    assert!(clusters.contains("seed-1") && clusters.contains("0.912"));
}

#[test]
fn the_reads_say_what_is_off() {
    let audit = daemon_ok(
        &["audit"],
        "GET /api/daemon/audit?limit=20",
        r#"{"enabled":false,"reason":"Daemon mode is not enabled in the running Strada (start it with --daemon)"}"#,
    );
    assert!(
        audit
            .stdout
            .contains("Daemon mode is not enabled in the running Strada")
    );
    let preview = daemon_ok(
        &["memory:consolidation-preview"],
        "GET /api/consolidation/preview",
        r#"{"enabled":false}"#,
    );
    assert!(
        preview
            .stdout
            .contains("Memory consolidation is not active in the running Strada")
    );
}

#[test]
fn notifications_checks_the_level_filter_before_reading() {
    let ran = daemon(&["notifications", "--level", "loud"], &[]);
    assert!(ran.stderr.contains("Invalid level filter: loud"));
    assert!(ran.requests.is_empty());
    assert_eq!(ran.code, 1.0);
}
