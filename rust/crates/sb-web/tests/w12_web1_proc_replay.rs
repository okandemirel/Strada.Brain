//! The original's workspace refusals of what Linux refuses whoever asks: the list failure, the
//! read failure and a denied read (`fixtures/sb-web/W12-WEB1/routes.ts`).

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;
mod w10_web2_ws_support;

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::Duration;

use sb_js::json::{self, Value};
use sb_web::dashboard::workspace_routes::handle_workspace_route;
use w10_web2_ws_support::{request, route};

#[test]
fn what_linux_refuses_is_answered_as_the_original_answers_it() {
    let text = sb_replay::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-web/W12-WEB1/routes.json"
    ))
    .unwrap();
    let all = json::parse(&text).unwrap();
    let cases = all.get("linux").unwrap().as_array().unwrap().to_vec();
    assert_eq!(cases.len(), 3);
    // `true` ends and its parent, by then `sleep`, never waits for it.
    let mut parent = Command::new("sh")
        .args(["-c", "true & echo $!; exec sleep 60"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ended = String::new();
    BufReader::new(parent.stdout.take().unwrap())
        .read_line(&mut ended)
        .unwrap();
    let ended = format!("/proc/{}", ended.trim());
    for _ in 0..6000 {
        let stat = std::fs::read_to_string(format!("{ended}/stat")).unwrap();
        if stat.contains(") Z ") {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    sb_rt::run(async move {
        for case in cases {
            let field = |key: &str| case.get(key).unwrap().as_str().unwrap().to_string_lossy();
            let at = match field("root").as_str() {
                "ended" => ended.clone(),
                "self" => "/proc/self".to_owned(),
                _ => "/proc/sys/vm".to_owned(),
            };
            let server = route(move |exchange| {
                handle_workspace_route(&exchange.req.url, "GET", exchange, Some(&at))
            });
            let url = field("url");
            let reply = request(&server, "GET", &url, &[]).await;
            let answer = case.get("answer").and_then(Value::as_array).unwrap();
            assert_eq!(
                Some(f64::from(reply.status)),
                answer[0].as_number(),
                "{url}"
            );
            let body = answer[1].as_str().unwrap().to_string_lossy();
            assert_eq!(String::from_utf8_lossy(&reply.body), body, "{url}");
        }
    })
    .unwrap();
    parent.kill().unwrap();
    parent.wait().unwrap();
}
