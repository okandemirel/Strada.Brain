//! The cases of `src/gateway/supervisor-death.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::rc::Rc;

use sb_app::core::boot_report::take_supervisor_death_marker;
use sb_app::gateway::supervisor_death::{
    LastExit, SupervisorDeathOptions, SupervisorDeathOutcome, SupervisorDeathReport,
    TelegramTarget, announce_supervisor_death, describe_supervisor_death,
    telegram_chat_ids_from_env,
};
use sb_js::json::{self, Value};
use sb_log::runtime_paths::Env;
use sb_net::net::{Fetch, Headers, RequestInit, Response, Thrown};
use sb_replay::TempDir;
use sb_rt::{Task, run};
use sb_security::security::browser_security::FetchBody;

fn report() -> SupervisorDeathReport {
    SupervisorDeathReport {
        at: "2026-09-10T12:00:00.000Z".to_owned(),
        restarts: 10.0,
        max_restarts: 10.0,
        last_exit: LastExit {
            code: Some(1.0),
            signal: None,
        },
        entry_point: "/install/dist/index.js".to_owned(),
        log_hint: "/install/.strada/logs/strada-brain.log".to_owned(),
    }
}

/// Records each request; the second one is refused.
#[derive(Default)]
struct FakeFetch {
    calls: RefCell<Vec<(String, String)>>,
}

impl Fetch for FakeFetch {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let body = match init.body {
            Some(FetchBody::Text(text)) => text,
            _ => String::new(),
        };
        let mut calls = self.calls.borrow_mut();
        calls.push((url.to_owned(), body));
        let status = if calls.len() == 2 { 500.0 } else { 200.0 };
        let done = Task::pending();
        done.settle(Ok(Response::new(status, Headers::new(), None)));
        done
    }
}

fn announce(
    marker_path: String,
    telegram: Option<TelegramTarget>,
    fetch: Rc<FakeFetch>,
) -> SupervisorDeathOutcome {
    run(async move {
        announce_supervisor_death(
            report(),
            SupervisorDeathOptions {
                marker_path,
                telegram,
                fetch,
                timeout_ms: None,
            },
        )
        .await
    })
    .unwrap()
}

fn outcome(marker_written: bool, attempted: f64, delivered: f64) -> SupervisorDeathOutcome {
    SupervisorDeathOutcome {
        marker_written,
        telegram_attempted: attempted,
        telegram_delivered: delivered,
    }
}

#[test]
fn writes_the_marker_atomically_and_messages_every_allowed_telegram_user_counting_what_landed() {
    let dir = TempDir::new().unwrap();
    let fetch = Rc::new(FakeFetch::default());
    let telegram = TelegramTarget {
        token: "123:abc".to_owned(),
        chat_ids: vec!["11".to_owned(), "22".to_owned(), "33".to_owned()],
    };
    let marker = dir.join(".strada/supervisor-dead.json");
    assert_eq!(
        announce(marker.clone(), Some(telegram), fetch.clone()),
        outcome(true, 3.0, 2.0)
    );
    let left: Vec<String> = fs::read_dir(dir.join(".strada"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, ["supervisor-dead.json"]);
    let written = json::parse(&fs::read_to_string(&marker).unwrap()).unwrap();
    assert_eq!(
        written.get("restarts").and_then(Value::as_number),
        Some(10.0)
    );
    let calls = fetch.calls.borrow();
    assert_eq!(
        calls[0].0,
        "https://api.telegram.org/bot123:abc/sendMessage"
    );
    let body = json::parse(&calls[0].1).unwrap();
    let text = |key| {
        body.get(key)
            .and_then(Value::as_str)
            .unwrap()
            .to_string_lossy()
    };
    assert_eq!(text("chat_id"), "11");
    assert!(text("text").contains("exited 11 times (limit 10), last with exit code 1"));
}

#[test]
fn with_no_telegram_configured_only_the_marker_is_written() {
    let dir = TempDir::new().unwrap();
    let got = announce(dir.join("m.json"), None, Rc::default());
    assert_eq!(got, outcome(true, 0.0, 0.0));
}

#[test]
fn reads_the_token_and_allowlist_from_the_environment_and_names_a_signal_when_there_was_one() {
    let env = |pairs: &[(&str, &str)]| -> Env {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    };
    assert_eq!(
        telegram_chat_ids_from_env(&env(&[
            ("TELEGRAM_BOT_TOKEN", "t"),
            ("ALLOWED_TELEGRAM_USER_IDS", "1, 2,x,3")
        ])),
        Some(TelegramTarget {
            token: "t".to_owned(),
            chat_ids: vec!["1".to_owned(), "2".to_owned(), "3".to_owned()],
        })
    );
    assert_eq!(
        telegram_chat_ids_from_env(&env(&[("TELEGRAM_BOT_TOKEN", "t")])),
        None
    );
    assert_eq!(
        telegram_chat_ids_from_env(&env(&[("ALLOWED_TELEGRAM_USER_IDS", "1")])),
        None
    );
    let mut signalled = report();
    signalled.last_exit = LastExit {
        code: None,
        signal: Some("SIGKILL".to_owned()),
    };
    assert!(describe_supervisor_death(&signalled).contains("last with signal SIGKILL"));
}

#[test]
fn turns_the_marker_into_one_warning_sentence_and_removes_the_file() {
    let dir = TempDir::new().unwrap();
    let path = dir.join("supervisor-dead.json");
    fs::write(&path, json::stringify(&report().to_value()).unwrap()).unwrap();
    let line = take_supervisor_death_marker(&path).unwrap();
    assert!(line.contains(
        "The supervisor gave up before this boot (2026-09-10T12:00:00.000Z): the daemon exited 11 times (limit 10), last with exit code 1"
    ));
    assert!(!Path::new(&path).exists());
    assert_eq!(take_supervisor_death_marker(&path), None);
}
