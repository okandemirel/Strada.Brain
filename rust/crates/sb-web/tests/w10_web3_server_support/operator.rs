//! A server that writes a local operator credential, and the requests that use it.

#![allow(dead_code, clippy::unwrap_used, clippy::disallowed_methods)]

pub use sb_instance::core::operator_credential::OPERATOR_TOKEN_HEADER;
use serde_json::{Value, json};

use super::daemon::Daemon;
use super::{Reply, Server, Setup, get, headers, send};
use crate::common::TempDir;

pub const AGENT: &str = "123e4567-e89b-42d3-a456-426614174000";

/// One allowlisted route, a body it accepts, what it must reach and its success status.
pub struct Call {
    pub path: String,
    pub body: String,
    pub status: u16,
    /// The line the stand-ins note when it is reached; empty where state shows it.
    pub reaches: &'static str,
    /// The approval the path decides.
    pub approval: Option<String>,
}

/// Every allowlisted route. The two long operations answer 202: they start a job.
pub fn operator_calls(approve: &str, deny: &str) -> Vec<Call> {
    let call = |path: String, body: Value, reaches: &'static str| Call {
        path,
        body: body.to_string(),
        status: if matches!(reaches, "run_cycle" | "check_readiness") {
            202
        } else {
            200
        },
        reaches,
        approval: None,
    };
    let plain = |path: &str, body: Value, reaches| call(path.to_owned(), body, reaches);
    let mut calls = vec![
        plain(
            "/api/daemon/trigger",
            json!({"name": "nightly"}),
            "fire_now",
        ),
        plain("/api/daemon/circuit/reset", json!({"name": "nightly"}), ""),
        plain("/api/daemon/budget/reset", json!({}), "reset_budget"),
        plain("/api/daemon/digest/send", json!({}), "send_digest"),
        plain(
            "/api/daemon/notify",
            json!({"level": "high", "message": "hi"}),
            "notify",
        ),
        call(
            format!("/api/agents/{AGENT}/stop"),
            json!({"force": true}),
            "stop_agent",
        ),
        call(
            format!("/api/agents/{AGENT}/start"),
            json!({}),
            "start_agent",
        ),
        call(
            format!("/api/agents/{AGENT}/budget"),
            json!({"usd": 2.5}),
            "set_budget_cap",
        ),
        plain(
            "/api/delegations/tier",
            json!({"type": "code_review", "tier": "cheap"}),
            "",
        ),
        plain("/api/consolidation/run", json!({}), "run_cycle"),
        plain("/api/consolidation/undo", json!({"logId": "log-1"}), "undo"),
        plain("/api/deployment/check", json!({}), "check_readiness"),
    ];
    // `strada daemon approve|deny <id>`, the commands the approval notification names.
    for (id, verb) in [(approve, "approve"), (deny, "deny")] {
        let mut one = call(format!("/api/daemon/approvals/{id}/{verb}"), json!({}), "");
        one.approval = Some(id.to_owned());
        calls.push(one);
    }
    calls
}

pub struct Started {
    pub s: Server,
    pub port: u16,
    pub token: String,
    pub file: String,
    pub daemon: Daemon,
    approve: String,
    deny: String,
    _dir: TempDir,
}

pub fn with_credential(file: &str, dashboard_token: Option<&str>) -> Server {
    Setup {
        bind_host: Some("127.0.0.1".to_owned()),
        allowed_hosts: Some(Vec::new()),
        operator_credential_file: Some(file.to_owned()),
        dashboard_token: dashboard_token.map(str::to_owned),
        ..Default::default()
    }
    .build()
}

pub async fn start(dashboard_token: Option<&str>) -> Started {
    let dir = TempDir::new("web3-operator-");
    let file = dir.join(".strada/locks/abc.operator.json");
    let daemon = Daemon::new();
    let s = with_credential(&file, dashboard_token);
    daemon.wire(&s.server);
    let port = s.listen().await;
    let written: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let url = written["baseUrl"].as_str().unwrap();
    assert!(url.ends_with(&format!(":{port}")), "{url}");
    Started {
        token: written["token"].as_str().unwrap().to_owned(),
        approve: daemon.approval(),
        deny: daemon.approval(),
        s,
        port,
        file,
        daemon,
        _dir: dir,
    }
}

impl Started {
    pub fn calls(&self) -> Vec<Call> {
        // The open circuit a reset is to close.
        self.daemon.breaker.record_failure();
        operator_calls(&self.approve, &self.deny)
    }

    /// Whether what `call` acts on has been reached.
    pub fn reached(&self, call: &Call) -> bool {
        if let Some(id) = &call.approval {
            return !self.daemon.pending(id);
        }
        match call.path.as_str() {
            "/api/daemon/circuit/reset" => self.daemon.breaker.get_state().as_str() == "CLOSED",
            "/api/delegations/tier" => self.daemon.tier("code_review").is_some(),
            _ => self.daemon.calls.count(call.reaches) > 0,
        }
    }

    pub async fn post(&self, path: &str, extra: &[(String, String)], body: &str) -> Reply {
        post(self.port, path, extra, body).await
    }
}

/// A POST declaring JSON, unless `extra` declares otherwise.
pub async fn post(port: u16, path: &str, extra: &[(String, String)], body: &str) -> Reply {
    let mut all = headers(&[("Content-Type", "application/json")]);
    all.extend_from_slice(extra);
    send(port, "POST", path, &all, body).await
}

pub fn operator(token: &str) -> Vec<(String, String)> {
    headers(&[(OPERATOR_TOKEN_HEADER, token)])
}

pub async fn get_job(port: u16, id: &str, extra: &[(String, String)]) -> Reply {
    send(port, "GET", &format!("/api/daemon/jobs/{id}"), extra, "").await
}

/// The job once it has settled.
pub async fn settled(port: u16, id: &str) -> Value {
    for _ in 0..3000 {
        let job = get(port, &format!("/api/daemon/jobs/{id}")).await.json();
        if job["state"] != "running" {
            return job;
        }
        sb_rt::sleep(5.0).await;
    }
    panic!("the job never settled");
}

/// A job start's result: the 202's job polled until it is done.
pub async fn job_result(port: u16, started: &Reply) -> Value {
    assert_eq!(started.status, 202, "{}", started.text());
    let id = started.json()["jobId"].as_str().unwrap().to_owned();
    let job = settled(port, &id).await;
    assert_eq!(job["state"], "done", "{job}");
    job["result"].clone()
}
