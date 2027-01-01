//! `src/channels/web/channel.verify-spawn.test.ts`.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::TempDir;
use common::web::{Setup, Ws, until};
use sb_config::config::config::load_config;
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::{AppError, LocalFuture};
use sb_proc::host::{Child, ChildEvent, ExitStatus, Host, Listener, ProcError, SpawnSpec};
use sb_rt::set_timeout;
use serde_json::json;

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
const CHILD: &str = "STRADA_TEST_VERIFY_CHILD";

#[test]
fn runs_in_the_configured_project_directory() {
    if std::env::var_os(CHILD).is_some() {
        sb_rt::run(check()).unwrap();
        return;
    }
    // `getCachedConfig().unityProjectPath` comes from the process environment, which only a
    // child of this test binary can be given. Its launch directory is not the project.
    let project = TempDir::new("strada-verify-project");
    std::fs::write(project.join("package.json"), "{}").unwrap();
    check_in_a_child(&project);
}

/// libuv on Windows asks for the attributes of the path itself, so `access` finds a link that
/// leads nowhere.
#[cfg(windows)]
#[test]
fn a_package_json_that_leads_nowhere_is_there() {
    let project = TempDir::new("strada-verify-project");
    sb_log::node_fs::symlink(&project.join("nosuch"), &project.join("package.json")).unwrap();
    check_in_a_child(&project);
}

fn check_in_a_child(project: &TempDir) {
    let launch = TempDir::new("strada-verify-launch");
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "runs_in_the_configured_project_directory"])
        .current_dir(launch.path())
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
    let path = std::env::var(PROJECT).unwrap();
    assert_eq!(load_config(None).unwrap().unity_project_path, path);

    let npm = Rc::new(FakeNpm::default());
    let spawns = npm.0.clone();
    let (channel, _dir) = Setup {
        host: Some(npm),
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
    assert_eq!(spec.cwd.as_deref(), Some(path.as_str()));
    if cfg!(windows) {
        // "uses npm.cmd through a shell on Windows": Node's own spawn under `shell: true`.
        assert_eq!(spec.file, "cmd.exe");
        assert_eq!(spec.args, ["/d", "/s", "/c", "\"npm.cmd run build\""]);
        assert!(spec.verbatim);
    } else {
        assert_eq!(spec.file, "npm");
        assert_eq!(spec.args, ["run", "build"]);
        assert!(!spec.verbatim);
    }
}
