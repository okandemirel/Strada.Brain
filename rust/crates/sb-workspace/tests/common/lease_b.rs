//! More of what the lease cases share: scripted and watched command runners, the lease's
//! sidecar files and a crashed owner.

#![allow(dead_code, unused_imports, clippy::unwrap_used)]

use std::cell::Cell;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;

use sb_js::json::{self, Object, Value};
use sb_workspace::agents::multi::workspace_change_review::default_runner;
use sb_workspace::agents::multi::workspace_commit_result::WorkspaceCommitResult;
pub use sb_workspace::agents::multi::workspace_lease_manager::{
    WorkspaceCommandFuture, WorkspaceCommandParams, WorkspaceCommandResult, WorkspaceCommandRunner,
    WorkspaceLeaseManager, WorkspaceLeaseManagerOptions, WorkspaceLeaseRequest,
};

pub use sb_contracts::agents::multi::workspace_lease_manager::{
    WorkspaceLease, WorkspaceLeaseKind,
};

const IDENTITY: [&str; 12] = [
    "-c",
    "user.email=a@b",
    "-c",
    "user.name=t",
    "-c",
    "protocol.file.allow=always",
    "-c",
    "commit.gpgsign=false",
    "-c",
    "tag.gpgsign=false",
    "-c",
    "advice.detachedHead=false",
];

/// `git` in `cwd` as the test user, everything it wrote; panics when git fails.
pub fn git_raw(cwd: &str, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(IDENTITY)
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} in {cwd}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// [`git_raw`], trimmed.
pub fn git(cwd: &str, args: &[&str]) -> String {
    git_raw(cwd, args).trim().to_owned()
}

pub fn write(root: &str, rel: &str, content: impl AsRef<[u8]>) -> String {
    let file = format!("{root}/{rel}");
    std::fs::create_dir_all(Path::new(&file).parent().unwrap()).unwrap();
    std::fs::write(&file, content).unwrap();
    file
}

pub fn text(file: &str) -> String {
    std::fs::read_to_string(file).unwrap()
}

pub fn there(file: &str) -> bool {
    Path::new(file).exists()
}

pub fn rm(file: &str) {
    std::fs::remove_file(file).unwrap();
}

/// `utimesSync(file, at, at)`, `at` being `offset_ms` from now.
pub fn touch(file: &str, offset_ms: i64) {
    let step = std::time::Duration::from_millis(offset_ms.unsigned_abs());
    let now = std::time::SystemTime::now();
    let at = if offset_ms < 0 {
        now - step
    } else {
        now + step
    };
    let times = std::fs::FileTimes::new().set_accessed(at).set_modified(at);
    super::common::for_times(file).set_times(times).unwrap();
}

pub fn request(label: &str) -> WorkspaceLeaseRequest {
    WorkspaceLeaseRequest {
        label: Some(label.to_owned()),
        ..Default::default()
    }
}

pub fn temp_copy_request(label: &str) -> WorkspaceLeaseRequest {
    WorkspaceLeaseRequest {
        force_temp_copy: true,
        ..request(label)
    }
}

pub fn options(project: &str, lease_root: &str) -> WorkspaceLeaseManagerOptions {
    WorkspaceLeaseManagerOptions {
        project_root: project.to_owned(),
        lease_root: Some(lease_root.to_owned()),
        ..Default::default()
    }
}

pub fn manager_over(project: &str, lease_root: &str) -> WorkspaceLeaseManager {
    WorkspaceLeaseManager::new(options(project, lease_root)).unwrap()
}

pub fn manager_running(
    project: &str,
    lease_root: &str,
    runner: WorkspaceCommandRunner,
) -> WorkspaceLeaseManager {
    WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
        command_runner: Some(runner),
        ..options(project, lease_root)
    })
    .unwrap()
}

/// `lease.commit()` then `lease.release()`.
pub async fn publish(lease: &Rc<dyn WorkspaceLease>) -> WorkspaceCommitResult {
    let result = super::common::Slashed::slashed(lease.commit().await.unwrap());
    lease.release().await.unwrap();
    result
}

pub fn answer(exit_code: i64, stdout: &str, stderr: &str) -> WorkspaceCommandFuture {
    let result = WorkspaceCommandResult {
        stdout: stdout.to_owned(),
        stderr: stderr.to_owned(),
        exit_code,
        timed_out: false,
        duration_ms: 1.0,
    };
    Box::pin(std::future::ready(Ok(result)))
}

/// The command run for real and to its end at the call, as `spawnSync` does.
pub fn spawn_sync(spec: &WorkspaceCommandParams) -> WorkspaceCommandFuture {
    let mut command = Command::new(&spec.command);
    command.args(&spec.args).current_dir(&spec.cwd);
    if let Some(env) = &spec.env {
        command.env_clear();
        for (key, value) in env {
            if let Some(value) = value {
                command.env(key, value);
            }
        }
    }
    let done = command.output().unwrap();
    answer(
        done.status.code().unwrap_or(1).into(),
        &String::from_utf8_lossy(&done.stdout),
        &String::from_utf8_lossy(&done.stderr),
    )
}

#[derive(Clone, Copy, PartialEq)]
pub enum When {
    Before,
    After,
}

/// A runner that runs `act` once, right before or right after the first git call `at` picks.
pub fn acting(
    at: fn(&[String]) -> bool,
    when: When,
    act: impl Fn() + 'static,
) -> WorkspaceCommandRunner {
    let done = Cell::new(false);
    let act = Rc::new(act);
    let real = default_runner();
    Rc::new(
        move |spec: WorkspaceCommandParams| -> WorkspaceCommandFuture {
            let now = !done.get() && at(&spec.args);
            if now {
                done.set(true);
            }
            if now && when == When::Before {
                act();
            }
            let running = real(spec);
            let act = act.clone();
            Box::pin(async move {
                let result = running.await;
                if now && when == When::After {
                    act();
                }
                result
            })
        },
    )
}

pub fn has(args: &[String], word: &str) -> bool {
    args.iter().any(|arg| arg == word)
}

pub fn read_record(file: &str) -> Object {
    json::parse(&text(file))
        .unwrap()
        .as_object()
        .unwrap()
        .clone()
}

pub fn write_record(file: &str, record: Object) {
    std::fs::write(file, json::stringify(&Value::from(record)).unwrap()).unwrap();
}

/// The owner is recorded as a process that is not running.
pub fn abandon(lease_path: &str) {
    let owner = format!("{lease_path}/.strada-lease-owner.json");
    let mut record = read_record(&owner);
    record.insert("pid", 2_147_483_000.0);
    write_record(&owner, record);
}

pub fn basename(file: &str) -> String {
    Path::new(file)
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}
