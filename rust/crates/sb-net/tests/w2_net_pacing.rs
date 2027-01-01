//! The start pacing replays as recorded from the original, under each spelling of
//! `PROVIDER_MIN_REQUEST_INTERVAL_MS`. The variable is read once, so every case runs in a
//! process of its own.

#![allow(clippy::unwrap_used)]

mod stub;

use std::cell::RefCell;
use std::process::Command;
use std::rc::Rc;

use sb_js::json::{self, Value};
use sb_net::common::fetch_with_retry::{FetchWithRetryOptions, fetch_with_retry};
use sb_net::net::{Fetch, Headers, RequestInit, Response, Thrown};
use sb_rt::{Task, date_now, set_timeout, sleep, start};
use stub::{on_fake_timers, settled};

const VARIABLE: &str = "PROVIDER_MIN_REQUEST_INTERVAL_MS";
const CALLS: &str = "SB_NET_PACING_CALLS";

type Sent = Rc<RefCell<Vec<(String, f64)>>>;

struct Sink {
    sent: Sent,
    t0: f64,
}

impl Fetch for Sink {
    fn fetch(&self, url: &str, _init: RequestInit) -> Task<Result<Response, Thrown>> {
        let id = url.rsplit('/').next().unwrap().to_owned();
        self.sent.borrow_mut().push((id, date_now() - self.t0));
        let headers = Headers::from_init(&[]).unwrap();
        settled(Ok(Response::new(200.0, headers, None)))
    }

    fn random(&self) -> f64 {
        0.5
    }
}

fn number(value: &Value) -> f64 {
    match value {
        Value::Number(n) => *n,
        other => unreachable!("not a number: {other:?}"),
    }
}

fn items(value: &Value) -> &[Value] {
    match value {
        Value::Array(items) => items,
        other => unreachable!("not an array: {other:?}"),
    }
}

fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.to_string_lossy(),
        other => unreachable!("not a string: {other:?}"),
    }
}

/// The child: makes the calls and prints `[[id, at], ..]`.
#[test]
fn pacing_child() {
    let Ok(calls) = std::env::var(CALLS) else {
        return;
    };
    let calls = json::parse(&calls).unwrap();
    on_fake_timers(async move {
        let sent: Sent = Rc::default();
        let sink = Rc::new(Sink {
            sent: sent.clone(),
            t0: date_now(),
        });
        let open = Rc::new(RefCell::new(items(&calls).len()));
        for (id, call) in items(&calls).iter().enumerate() {
            let at = number(&items(call)[0]);
            let caller = text(&items(call)[1]);
            let (sink, open) = (sink.clone(), open.clone());
            let own = move || {
                let options = FetchWithRetryOptions {
                    caller_name: Some(caller),
                    ..FetchWithRetryOptions::default()
                };
                let url = format!("https://p.test/{id}");
                let call = fetch_with_retry(sink, url, RequestInit::default(), options);
                drop(start(async move {
                    call.await.unwrap();
                    *open.borrow_mut() -= 1;
                }));
            };
            if at == 0.0 {
                own();
            } else {
                set_timeout(at, own);
            }
        }
        while *open.borrow() > 0 {
            sleep(1000.0).await;
        }
        let shown: Vec<String> = sent
            .borrow()
            .iter()
            .map(|(id, at)| format!("[{id},{at}]"))
            .collect();
        println!("SENT[{}]", shown.join(","));
    });
}

#[test]
fn replays_the_recorded_pacing() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-net/pacing.json"
    );
    let fixture = json::parse(&sb_replay::read_to_string(path).unwrap()).unwrap();
    let cases = items(fixture.get("cases").unwrap());
    assert!(cases.len() >= 12);
    for case in cases {
        let input = case.get("in").unwrap();
        let value = text(input.get("value").unwrap());
        let calls = json::stringify(input.get("calls").unwrap()).unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["pacing_child", "--exact", "--nocapture", "--test-threads=1"])
            .env(VARIABLE, &value)
            .env(CALLS, calls)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stdout);
        let sent = said
            .split("SENT")
            .nth(1)
            .and_then(|rest| rest.lines().next())
            .unwrap_or_else(|| panic!("{value:?}: {said}"));
        let expected = json::stringify(case.get("ok").unwrap()).unwrap();
        assert_eq!(
            json::parse(sent).unwrap(),
            json::parse(&expected).unwrap(),
            "{value:?}"
        );
    }
}
