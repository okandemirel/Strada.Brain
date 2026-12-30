//! `dashboard/server.operator-token.test.ts`: the local operator credential. The case that
//! reads the logger is in `w10_web3_server_log_test`.

#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::string_slice)]

mod common;
mod w10_web3_server_support;

use base64::Engine;
use sb_contracts::config::subsystem_config_types::ModelTier;
use sb_security::channels::web::instance_access::owner_only_proxy_surface;
use sb_web::dashboard::server_daemon_control_routes::is_local_operator_route;
use serde_json::{Value, json};

use common::TempDir;
use w10_web3_server_support::operator::*;
use w10_web3_server_support::*;

/// Runs a case on a shared instance.
fn case<F: std::future::Future<Output = ()> + 'static>(body: F) {
    sb_rt::run(async {
        shared_instance();
        body.await;
    })
    .unwrap();
}

fn bearer() -> Vec<(String, String)> {
    headers(&[("Authorization", "Bearer dashboard-secret")])
}

#[test]
fn is_written_while_the_dashboard_listens_with_its_url_pid_and_a_fresh_token_for_this_user_only() {
    case(async {
        let started = start(None).await;
        let written: Value =
            serde_json::from_slice(&std::fs::read(&started.file).unwrap()).unwrap();
        assert_eq!(
            written["baseUrl"],
            format!("http://127.0.0.1:{}", started.port)
        );
        assert_eq!(written["pid"], std::process::id());
        let token = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(written["token"].as_str().unwrap())
            .unwrap();
        assert_eq!(token.len(), 32);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&started.file)
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        started.s.stop().await;
    });
}

#[test]
fn is_removed_on_stop() {
    case(async {
        let started = start(None).await;
        started.s.stop().await;
        assert!(!std::path::Path::new(&started.file).exists());
    });
}

#[test]
fn is_left_alone_on_stop_when_another_run_has_replaced_it() {
    case(async {
        let started = start(None).await;
        let newer =
            json!({"baseUrl": "http://127.0.0.1:1", "pid": 999_999, "token": "x".repeat(43)})
                .to_string();
        std::fs::write(&started.file, &newer).unwrap();
        started.s.stop().await;
        assert_eq!(std::fs::read_to_string(&started.file).unwrap(), newer);
    });
}

/// How many route patterns `is_local_operator_route` lists: its URLs, and the two it matches
/// by shape.
fn listed_patterns() -> usize {
    let source = include_str!("../src/dashboard/server_daemon_control_routes.rs");
    let body = &source[source.find("pub fn is_local_operator_route").unwrap()..];
    let body = &body[..body.find("\n}\n").unwrap()];
    let listed = &body[body.find("matches!(").unwrap()..body.find("agent_action").unwrap()];
    let urls = listed.matches("\"/api/").count();
    let shapes = ["agent_action(", "is_approval_decision("]
        .into_iter()
        .filter(|call| body.contains(call))
        .count();
    urls + shapes
}

#[test]
fn allowlists_only_routes_that_are_owner_only_for_every_other_caller() {
    let samples = operator_calls("approval-1", "approval-2");
    // Three agent actions share one pattern, approve and deny another.
    assert_eq!(samples.len(), listed_patterns() + 3);
    for call in samples {
        assert!(is_local_operator_route("POST", &call.path), "{}", call.path);
        assert_eq!(
            owner_only_proxy_surface(&call.path).map(|s| s.as_str()),
            Some("instance:control"),
            "{}",
            call.path
        );
    }
}

#[test]
fn is_accepted_on_every_allowlisted_route_with_no_origin_bearer_or_owner_identity() {
    case(async {
        let started = start(None).await;
        for call in started.calls() {
            let reply = started
                .post(&call.path, &operator(&started.token), &call.body)
                .await;
            assert_eq!(reply.status, call.status, "{}: {}", call.path, reply.text());
            until(&call.path, || started.reached(&call)).await;
        }
        started.s.stop().await;
    });
}

#[test]
fn stands_in_for_the_dashboard_bearer_on_those_routes() {
    case(async {
        let started = start(Some("dashboard-secret")).await;
        let path = "/api/daemon/budget/reset";
        let reply = started.post(path, &operator(&started.token), "{}").await;
        assert_eq!(reply.status, 200);
        assert_eq!(started.daemon.calls.count("reset_budget"), 1);
        started.s.stop().await;
    });
}

#[test]
fn with_a_wrong_or_missing_token_falls_through_to_the_existing_gates() {
    case(async {
        let path = "/api/daemon/budget/reset";
        let started = start(None).await;
        for header in [
            Vec::new(),
            operator("wrong"),
            operator(&format!("{}x", started.token)),
            operator(&started.token[1..]),
        ] {
            assert_eq!(started.post(path, &header, "{}").await.status, 403);
        }
        assert_eq!(started.daemon.calls.count("reset_budget"), 0);
        started.s.stop().await;

        let guarded = start(Some("dashboard-secret")).await;
        let reply = guarded.post(path, &operator("wrong"), "{}").await;
        assert_eq!(reply.status, 401);
        assert_eq!(guarded.daemon.calls.count("reset_budget"), 0);
        guarded.s.stop().await;
    });
}

#[test]
fn is_ignored_anywhere_but_its_header_never_read_from_a_query_string() {
    case(async {
        let started = start(None).await;
        let in_query = format!(
            "/api/daemon/budget/reset?{OPERATOR_TOKEN_HEADER}={}",
            started.token
        );
        assert_eq!(started.post(&in_query, &[], "{}").await.status, 403);
        let also = format!("/api/daemon/budget/reset?token={}", started.token);
        let reply = started.post(&also, &operator(&started.token), "{}").await;
        assert_eq!(reply.status, 403);
        assert_eq!(started.daemon.calls.count("reset_budget"), 0);
        started.s.stop().await;
    });
}

#[test]
fn opens_no_route_outside_the_allowlist() {
    case(async {
        let started = start(Some("dashboard-secret")).await;
        let token = operator(&started.token);
        // A mutation the CLI does not make.
        let stop = started.post("/api/daemon/stop", &token, "{}").await;
        assert_eq!(stop.status, 401);
        // A read: still the bearer's.
        let read = send(started.port, "GET", "/api/daemon/audit", &token, "").await;
        assert_eq!(read.status, 401);
        // An allowlisted path under another method.
        let mut put = token.clone();
        put.extend(headers(&[("Content-Type", "application/json")]));
        let put = send(started.port, "PUT", "/api/daemon/budget/reset", &put, "{}").await;
        assert_eq!(put.status, 401);
        assert_eq!(started.daemon.calls.count("reset_budget"), 0);
        assert_eq!(started.daemon.calls.count("stop"), 0);
        started.s.stop().await;
    });
}

#[test]
fn refuses_a_foreign_origin_with_or_without_the_token() {
    case(async {
        let started = start(None).await;
        let path = "/api/daemon/budget/reset";
        let mut foreign = headers(&[("Origin", "https://evil.example")]);
        assert_eq!(started.post(path, &foreign, "{}").await.status, 403);
        foreign.extend(operator(&started.token));
        assert_eq!(started.post(path, &foreign, "{}").await.status, 403);
        assert_eq!(started.daemon.calls.count("reset_budget"), 0);
        started.s.stop().await;
    });
}

#[test]
fn never_approves_a_cors_preflight_so_a_page_cannot_send_the_header_cross_origin() {
    case(async {
        let started = start(None).await;
        let asked = format!("{OPERATOR_TOKEN_HEADER}, content-type");
        let preflight = headers(&[
            ("Origin", "https://evil.example"),
            ("Access-Control-Request-Method", "POST"),
            ("Access-Control-Request-Headers", &asked),
        ]);
        for call in started.calls() {
            let reply = send(started.port, "OPTIONS", &call.path, &preflight, "").await;
            for name in [
                "access-control-allow-origin",
                "access-control-allow-headers",
                "access-control-allow-methods",
            ] {
                assert_eq!(reply.header(name), None, "{} {name}", call.path);
            }
            assert!(!started.reached(&call), "{}", call.path);
        }
        started.s.stop().await;
    });
}

#[test]
fn refuses_a_guest_identity_on_every_new_owner_only_route_and_serves_the_owner() {
    case(async {
        let started = start(None).await;
        let page = |profile: &str| {
            let origin = format!("http://127.0.0.1:{}", started.port);
            let mut all = headers(&[("Origin", &origin)]);
            all.extend(as_profile(profile));
            all
        };
        for call in started.calls() {
            let guest = started.post(&call.path, &page(GUEST), &call.body).await;
            assert_eq!(guest.status, 403, "{}", call.path);
            assert!(!started.reached(&call), "{}", call.path);
            let owner = started.post(&call.path, &page(OWNER), &call.body).await;
            assert_eq!(owner.status, call.status, "{}: {}", call.path, owner.text());
            until(&call.path, || started.reached(&call)).await;
        }
        started.s.stop().await;
    });
}

#[test]
fn requires_a_json_body_by_declared_type_validated_before_anything_changes() {
    case(async {
        let started = start(None).await;
        let token = operator(&started.token);
        let reset = "/api/daemon/budget/reset";
        for kind in [
            "text/plain",
            "application/x-www-form-urlencoded",
            "multipart/form-data; boundary=x",
        ] {
            let mut all = token.clone();
            all.extend(headers(&[("Content-Type", kind)]));
            let reply = send(started.port, "POST", reset, &all, "{}").await;
            assert_eq!(reply.status, 415, "{kind}");
        }
        let budget = format!("/api/agents/{AGENT}/budget");
        for (path, body) in [
            (reset, r#"{"all":true}"#),
            (reset, "null"),
            ("/api/daemon/notify", r#"{"level":"loud","message":"x"}"#),
            (budget.as_str(), r#"{"usd":-1}"#),
        ] {
            assert_eq!(started.post(path, &token, body).await.status, 400, "{body}");
        }
        for name in ["reset_budget", "notify", "set_budget_cap"] {
            assert_eq!(started.daemon.calls.count(name), 0, "{name}");
        }
        started.s.stop().await;
    });
}

#[test]
fn fires_resets_and_persists_by_trigger_name_and_names_a_trigger_it_cannot_find() {
    case(async {
        let started = start(None).await;
        let token = operator(&started.token);
        let fired = started
            .post("/api/daemon/trigger", &token, r#"{"name":"nightly"}"#)
            .await;
        assert_eq!(fired.status, 200);
        assert_eq!(
            fired.json(),
            json!({"trigger": "nightly", "status": "submitted", "taskId": "task_1"})
        );
        assert_eq!(started.daemon.calls.of("fire_now"), ["fire_now nightly"]);

        let missing = started
            .post("/api/daemon/trigger", &token, r#"{"name":"nope"}"#)
            .await;
        assert_eq!(missing.status, 404);
        assert_eq!(
            missing.json(),
            json!({"trigger": "nope", "status": "not_found", "error": "Trigger 'nope' not found"})
        );

        started.daemon.breaker.record_failure();
        started
            .post("/api/daemon/circuit/reset", &token, r#"{"name":"nightly"}"#)
            .await;
        let stored = started.daemon.storage.get_all_circuit_states().unwrap();
        assert_eq!(stored.len(), 1);
        let (name, circuit) = &stored[0];
        assert_eq!(name, "nightly");
        assert_eq!(circuit.state.as_str(), "CLOSED");
        assert_eq!(circuit.consecutive_failures, 0.0);
        // A time of 0 is stored as no time.
        assert_eq!(circuit.last_failure_time.unwrap_or(0.0), 0.0);
        assert_eq!(circuit.cooldown_ms, 1000.0);
        started.s.stop().await;
    });
}

#[test]
fn passes_arguments_through_as_the_commands_give_them() {
    case(async {
        let started = start(None).await;
        let token = operator(&started.token);
        let calls = &started.daemon.calls;
        let post = async |path: String, body: &str| started.post(&path, &token, body).await;
        post(format!("/api/agents/{AGENT}/stop"), r#"{"force":true}"#).await;
        assert_eq!(calls.of("stop_agent"), [format!("stop_agent {AGENT} true")]);
        post(format!("/api/agents/{AGENT}/budget"), r#"{"usd":2.5}"#).await;
        assert_eq!(
            calls.of("set_budget_cap"),
            [format!("set_budget_cap {AGENT} 2.5")]
        );
        post(
            "/api/delegations/tier".to_owned(),
            r#"{"type":"code_review","tier":"cheap"}"#,
        )
        .await;
        assert_eq!(started.daemon.tier("code_review"), Some(ModelTier::Cheap));
        post(
            "/api/daemon/notify".to_owned(),
            r#"{"level":"high","message":"hi"}"#,
        )
        .await;
        assert_eq!(calls.of("notify"), ["notify high Manual test hi"]);

        let missing = post("/api/consolidation/undo".to_owned(), r#"{"logId":"log-2"}"#).await;
        assert_eq!(missing.status, 409);
        assert!(missing.json()["error"].as_str().unwrap().contains("log-2"));
        started.s.stop().await;
    });
}

#[test]
fn proposes_a_deployment_only_when_asked_to_and_only_when_ready() {
    case(async {
        let started = start(None).await;
        let token = operator(&started.token);
        let calls = &started.daemon.calls;
        let check = async |body: &str| {
            let reply = started.post("/api/deployment/check", &token, body).await;
            job_result(started.port, &reply).await
        };
        let checked = check("{}").await;
        assert_eq!(checked["ready"], true);
        assert!(checked.get("proposed").is_none(), "{checked}");
        assert_eq!(calls.count("fire_now"), 0);

        // The proposal is the deploy trigger's fire, on the readiness just checked.
        let proposed = check(r#"{"propose":true}"#).await;
        assert_eq!(
            (&proposed["ready"], &proposed["proposed"]),
            (&true.into(), &true.into())
        );
        assert_eq!(calls.of("fire_now"), ["fire_now deploy-readiness"]);
        assert_eq!(calls.of("propose"), ["propose deploy-readiness ready=true"]);
        assert_eq!(calls.count("check_readiness"), 2);
        assert_eq!(calls.count("trigger_readiness_check"), 0);

        // A gate that refuses the fire is reported, not a proposal.
        *calls.refuse_next.borrow_mut() = Some("cooling down".to_owned());
        let refused = check(r#"{"propose":true}"#).await;
        assert_eq!(refused["ready"], true);
        assert_eq!(refused["proposed"], false);
        assert_eq!(refused["proposalRefused"], "cooling down");
        started.s.stop().await;
    });
}

#[test]
fn serves_the_reads_the_cli_makes_and_a_digest_preview_sends_nothing() {
    case(async {
        let started = start(None).await;
        // Six decisions, so that the limit shows.
        for _ in 0..6 {
            let id = started.daemon.approval();
            started.daemon.queue.approve(&id, None).unwrap();
        }
        let read = async |path: &str| get(started.port, path).await.json();
        let audit = read("/api/daemon/audit?limit=5").await;
        assert_eq!(audit["enabled"], true);
        let entries = audit["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 5);
        assert_eq!(entries[0]["toolName"], "deployment");

        let history = read("/api/daemon/notifications?limit=3&level=high").await;
        assert_eq!(history, json!({"enabled": true, "entries": []}));
        assert_eq!(started.daemon.calls.of("history"), ["history 3 high"]);

        let preview = read("/api/daemon/digest/preview").await;
        assert_eq!(preview, json!({"enabled": true, "markdown": "**preview**"}));
        assert_eq!(started.daemon.calls.count("send_digest"), 0);

        let clusters = read("/api/consolidation/preview").await;
        assert_eq!(
            clusters,
            json!({"enabled": true, "clusters": [], "estimatedCostPerCluster": 0,
                "totalEstimatedCost": 0})
        );
        started.s.stop().await;
    });
}

/// A server with a credential file and no daemon.
async fn without_daemon(dir: &TempDir) -> (Server, u16, String) {
    let file = dir.join("no-daemon.operator.json");
    let s = with_credential(&file, None);
    let port = s.listen().await;
    let written: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    (s, port, written["token"].as_str().unwrap().to_owned())
}

#[test]
fn answers_503_for_a_change_and_enabled_false_for_a_read_without_daemon_mode() {
    case(async {
        let dir = TempDir::new("web3-operator-");
        let (s, port, token) = without_daemon(&dir).await;
        let change = post(port, "/api/daemon/budget/reset", &operator(&token), "{}").await;
        assert_eq!(change.status, 503);
        let error = change.json()["error"].as_str().unwrap().to_owned();
        assert!(error.contains("Daemon mode is not enabled"), "{error}");
        let audit = get(port, "/api/daemon/audit").await.json();
        assert_eq!(audit["enabled"], false);
        s.stop().await;
    });
}

#[test]
fn answers_202_at_once_reports_the_job_running_then_done_with_the_cycles_result() {
    case(async {
        let started = start(None).await;
        let finish: std::rc::Rc<std::cell::Cell<bool>> = Default::default();
        let waiting = finish.clone();
        *started.daemon.calls.next_cycle.borrow_mut() = Some(Box::pin(async move {
            until("the finish", move || waiting.get()).await;
            Ok(w10_web3_server_support::fakes::js(&json!({
                "status": "completed", "processed": 2, "remaining": 0, "clustersFound": 2,
                "costUsd": 0.01
            })))
        }));
        let token = operator(&started.token);
        let reply = started.post("/api/consolidation/run", &token, "{}").await;
        assert_eq!(reply.status, 202);
        let job = reply.json();
        assert_eq!(
            (&job["kind"], &job["state"]),
            (&"memory:consolidate".into(), &"running".into())
        );
        let id = job["jobId"].as_str().unwrap();

        let running = get_job(started.port, id, &[]).await;
        assert_eq!(running.status, 200);
        let running = running.json();
        assert_eq!(running["id"], id);
        assert_eq!(running["kind"], "memory:consolidate");
        assert_eq!(running["state"], "running");

        finish.set(true);
        let done = settled(started.port, id).await;
        assert_eq!(done["state"], "done");
        assert_eq!(done["result"]["status"], "completed");
        assert_eq!(done["result"]["processed"], 2);
        started.s.stop().await;
    });
}

#[test]
fn reports_a_failed_job_with_its_error() {
    case(async {
        let started = start(None).await;
        *started.daemon.calls.next_cycle.borrow_mut() = Some(Box::pin(async {
            Err(sb_contracts::AppError::new("LLM provider unavailable"))
        }));
        let token = operator(&started.token);
        let reply = started.post("/api/consolidation/run", &token, "{}").await;
        let id = reply.json()["jobId"].as_str().unwrap().to_owned();
        let failed = settled(started.port, &id).await;
        assert_eq!(failed["state"], "failed");
        assert_eq!(failed["error"], "LLM provider unavailable");
        started.s.stop().await;
    });
}

#[test]
fn runs_one_job_per_kind_a_second_start_is_a_409_naming_it_and_starts_nothing() {
    case(async {
        let started = start(None).await;
        started.daemon.calls.readiness_hangs.set(true);
        let token = operator(&started.token);
        let first = started.post("/api/deployment/check", &token, "{}").await;
        let id = first.json()["jobId"].as_str().unwrap().to_owned();

        let second = started
            .post("/api/deployment/check", &token, r#"{"propose":true}"#)
            .await;
        assert_eq!(second.status, 409);
        assert_eq!(
            second.json(),
            json!({"error": format!("A deploy:check job is already running: {id}"), "jobId": id})
        );
        assert_eq!(started.daemon.calls.count("check_readiness"), 1);

        // Another kind is not held up by it.
        let other = started.post("/api/consolidation/run", &token, "{}").await;
        assert_eq!(other.status, 202);
        started.s.stop().await;
    });
}

#[test]
fn answers_404_for_a_job_it_does_not_have() {
    case(async {
        let started = start(None).await;
        for id in [
            "0f8fad5b-d9cb-469f-a165-70867728950e",
            "not-a-job",
            "0F8FAD5B-D9CB-469F-A165-70867728950E",
        ] {
            let reply = get_job(started.port, id, &[]).await;
            assert_eq!(reply.status, 404, "{id}");
            let error = reply.json()["error"].as_str().unwrap().to_owned();
            assert!(error.contains("No such job"), "{error}");
        }
        started.s.stop().await;
    });
}

#[test]
fn serves_the_job_read_through_the_read_gates_the_bearer_never_the_operator_token() {
    case(async {
        let started = start(Some("dashboard-secret")).await;
        let token = operator(&started.token);
        let reply = started.post("/api/consolidation/run", &token, "{}").await;
        let id = reply.json()["jobId"].as_str().unwrap().to_owned();

        assert_eq!(get_job(started.port, &id, &token).await.status, 401);
        assert_eq!(get_job(started.port, &id, &[]).await.status, 401);
        assert_eq!(get_job(started.port, &id, &bearer()).await.status, 200);
        // A read, not an owner-only power: the portal's table does not list it.
        let path = format!("/api/daemon/jobs/{id}");
        assert!(owner_only_proxy_surface(&path).is_none());
        started.s.stop().await;
    });
}

#[test]
fn answers_a_runtime_without_deployment_at_once_with_no_job() {
    case(async {
        let dir = TempDir::new("web3-operator-");
        let (s, port, token) = without_daemon(&dir).await;
        let reply = post(port, "/api/deployment/check", &operator(&token), "{}").await;
        assert_eq!(reply.status, 200);
        assert_eq!(reply.json(), json!({"enabled": false}));
        s.stop().await;
    });
}
