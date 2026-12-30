//! The environment `npm` gets for a `verify:check_criterion`, over the names of
//! `rust/fixtures/sb-web/W10-WEBT1/held-out.json` (written by `record-held-out.ts` beside it).

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::TempDir;
use common::web::{Setup, Ws, until};
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::{AppError, LocalFuture};
use sb_proc::host::{Child, ChildEvent, ExitStatus, Host, Listener, ProcError, SpawnSpec};
use sb_rt::set_timeout;
use serde_json::{Value, json};

/// Records each spawn; the child closes with code 0 in a later turn. Nothing runs.
#[derive(Default)]
struct FakeNpm(Rc<RefCell<Vec<SpawnSpec>>>);

struct Gone;

impl Child for Gone {
    fn pid(&self) -> Option<i32> {
        None
    }
    fn kill(&self, _signal: &str) -> bool {
        false
    }
}

impl Host for FakeNpm {
    fn platform(&self) -> String {
        "linux".to_owned()
    }
    fn env(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn exec_path(&self) -> String {
        "/usr/bin/node".to_owned()
    }
    fn exists(&self, _path: &str) -> bool {
        true
    }
    fn now(&self) -> f64 {
        sb_rt::date_now()
    }
    fn spawn(&self, spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        self.0.borrow_mut().push(spec);
        set_timeout(0.0, move || {
            listener(ChildEvent::Close(ExitStatus {
                code: Some(0),
                signal: None,
            }));
        });
        Ok(Rc::new(Gone))
    }
    fn kill(&self, _pid: f64, _signal: &str) -> bool {
        false
    }
}

/// Set in the child process that runs the body.
const PROJECT: &str = "UNITY_PROJECT_PATH";
const CHILD: &str = "STRADA_TEST_VERIFY_ENV_CHILD";

#[test]
fn npm_gets_the_variables_the_original_gives_it() {
    if std::env::var_os(CHILD).is_some() {
        sb_rt::run(check()).unwrap();
        return;
    }
    // The project directory comes from the process environment, which only a child of this
    // test binary can be given.
    let project = TempDir::new("strada-verify-project");
    std::fs::write(project.join("package.json"), "{}").unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "npm_gets_the_variables_the_original_gives_it"])
        .env(CHILD, "1")
        .env(PROJECT, project.path())
        .env(
            "ANTHROPIC_API_KEY",
            ["sk-", "invented-key-for-a-test"].concat(),
        )
        .status()
        .unwrap();
    assert!(status.success());
}

async fn check() {
    let cases: Value = serde_json::from_str(include_str!(
        "../../../fixtures/sb-web/W10-WEBT1/held-out.json"
    ))
    .unwrap();
    let cases = cases["environment"].as_array().unwrap();
    assert_eq!(cases.len(), 2);
    for case in cases {
        environment(case).await;
    }
}

async fn environment(case: &Value) {
    let names = |list: &Value| -> Vec<String> {
        let list = list.as_array().unwrap().iter();
        list.map(|n| n.as_str().unwrap().to_owned()).collect()
    };
    let npm = Rc::new(FakeNpm::default());
    let spawns = npm.0.clone();
    let (channel, _dir) = Setup {
        host: Some(npm),
        env: names(&case["input"]["names"])
            .into_iter()
            .map(|name| (name, case["input"]["value"].as_str().unwrap().to_owned()))
            .collect(),
        ..Default::default()
    }
    .build();
    let listener = channel.test_listener();
    let ws = Ws::open(listener.port()).await;
    ws.send(&json!({ "type": "session_init" }));
    ws.wait_messages(2).await;
    let chat_id = ws.of_type("connected").last().unwrap()["chatId"]
        .as_str()
        .unwrap()
        .to_owned();
    channel.set_task_owner_resolver(Rc::new(move |_task| {
        let owner = chat_id.clone();
        let answer: LocalFuture<'static, Result<Option<String>, AppError>> =
            Box::pin(async move { Ok(Some(owner)) });
        answer
    }));

    ws.send(&json!({
        "type": "verify:check_criterion",
        "taskId": "task-1",
        "criterionId": "c1",
        "checkType": "build",
    }));
    until("the spawn", || !spawns.borrow().is_empty()).await;

    let spec = spawns.borrow()[0].clone();
    let mut got: Vec<String> = spec
        .env
        .unwrap()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    got.sort_by_key(|name| name.encode_utf16().collect::<Vec<_>>());
    assert_eq!(got, names(&case["original"]));
}
