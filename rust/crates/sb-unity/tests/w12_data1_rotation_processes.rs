//! Two processes of this test program share one home and a token endpoint that refuses a refresh
//! token it has already taken; the endpoint's state is files under the home. What they send and
//! leave is what the original did with two clients (`rotation.json`).

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::io::Write as _;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};

use sb_js::json::{self, Value};
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_replay::{Outcome, TempDir, load};
use sb_rt::{Task, sleep, start};
use sb_security::security::browser_security::FetchBody;
use sb_unity::agents::tools::unity::asset_store_cloud::{UnityAssetStoreClient, load_unity_link};
use sb_unity::assets_local::test_hooks::set_env;

/// Names the shared home to a child process.
const CHILD: &str = "W12_ROTATION_HOME";

struct Chunk(RefCell<Option<Vec<u8>>>);

impl BodyStream for Chunk {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        let read = self.0.borrow_mut().take();
        start(async move { Ok(read) })
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        start(async { Ok(()) })
    }
}

fn note(home: &str, line: &str) {
    let mut calls = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(format!("{home}/calls"))
        .unwrap();
    calls.write_all(format!("{line}\n").as_bytes()).unwrap();
}

struct Endpoint(String);

impl Fetch for Endpoint {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let reply = |status: u32, body: String| {
            let chunk = Chunk(RefCell::new(Some(body.into_bytes())));
            Response::new(f64::from(status), Headers::default(), Some(Rc::new(chunk)))
        };
        if !url.contains("oauth2/token") {
            let none = reply(200, "[]".to_owned());
            return start(async move { Ok(none) });
        }
        let home = &self.0;
        let Some(FetchBody::Text(body)) = init.body else {
            panic!("a token request has a text body");
        };
        let sent = body
            .split('&')
            .find_map(|pair| pair.strip_prefix("refresh_token="))
            .unwrap()
            .to_owned();
        // One rename succeeds, whichever process asks.
        if std::fs::rename(
            format!("{home}/valid-{sent}"),
            format!("{home}/taken-{sent}"),
        )
        .is_err()
        {
            note(home, &format!("refused {sent}"));
            let refused = reply(412, String::new());
            return start(async move { Ok(refused) });
        }
        note(home, &format!("took {sent}"));
        let next = std::fs::read_dir(home)
            .unwrap()
            .filter(|entry| {
                let name = entry.as_ref().unwrap().file_name();
                name.to_string_lossy().starts_with("taken-")
            })
            .count();
        let rotated = format!("rt-rotated-{next}000");
        std::fs::write(format!("{home}/valid-{rotated}"), "").unwrap();
        let answer = format!(
            r#"{{"access_token":"at-{next}","refresh_token":"{rotated}","expires_in":3600}}"#
        );
        let answer = reply(200, answer);
        start(async move {
            // The other process is at the lock while this one waits for its answer.
            sleep(500.0).await;
            Ok(answer)
        })
    }
}

fn wait_for(path: &str) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !Path::new(path).exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(Path::new(path).exists(), "no {path}");
}

/// What a child process does; nothing when the test program runs as usual.
#[test]
fn one_of_the_two_processes() {
    let Ok(home) = std::env::var(CHILD) else {
        return;
    };
    set_env(Some(vec![("HOME".to_owned(), home.clone())]));
    // Read before the start, so that both hold the first token.
    let link = load_unity_link().unwrap();
    let client = UnityAssetStoreClient::with_sync(link, Rc::new(Endpoint(home.clone())), true);
    std::fs::write(format!("{home}/ready-{}", std::process::id()), "").unwrap();
    wait_for(&format!("{home}/go"));
    let listed = sb_rt::run(async move {
        start(async move { client.list_purchases(50.0, 0.0).await.is_ok() }).await
    })
    .unwrap();
    assert!(listed);
}

#[test]
fn two_processes_send_each_refresh_token_once() {
    let cases = load(Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-goals/W12-DATA1/rotation.json"
    )))
    .unwrap();
    let case = &cases[0];
    let Outcome::Ok(expected) = &case.expect else {
        panic!("the recorded clients did not throw");
    };
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    std::fs::create_dir(tmp.join(".strada")).unwrap();
    let file = tmp.join(".strada/unity-asset-store.json");
    let link = case.input.get("link").unwrap();
    std::fs::write(&file, json::stringify(link).unwrap()).unwrap();
    std::fs::write(tmp.join("valid-rt-first-1234567"), "").unwrap();

    let mut children: Vec<_> = (0..2)
        .map(|_| {
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "one_of_the_two_processes", "--nocapture"])
                .env(CHILD, &home)
                .spawn()
                .unwrap()
        })
        .collect();
    for child in &children {
        wait_for(&tmp.join(&format!("ready-{}", child.id())));
    }
    std::fs::write(tmp.join("go"), "").unwrap();
    let ended: Vec<Value> = children
        .iter_mut()
        .map(|child| {
            let deadline = Instant::now() + Duration::from_secs(60);
            while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(child.try_wait().unwrap().is_some(), "a process hangs");
            let ok = child.wait().unwrap().success();
            Value::from(if ok { "fulfilled" } else { "rejected" })
        })
        .collect();

    let calls = std::fs::read_to_string(tmp.join("calls")).unwrap();
    let calls = calls.lines().map(Value::from).collect();
    let made = sb_replay::object([
        ("outcomes", Value::Array(ended)),
        ("calls", Value::Array(calls)),
        ("file", std::fs::read_to_string(&file).unwrap().into()),
    ]);
    assert_eq!(
        json::stringify(&made).unwrap(),
        json::stringify(expected).unwrap()
    );
}
