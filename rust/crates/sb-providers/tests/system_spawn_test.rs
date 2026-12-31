//! The spawners the product uses, which the original takes from `node:child_process`: what a
//! real program prints and how it ends. The programs are `sh`.
#![allow(clippy::unwrap_used)]

// Only the `sh` cases need these.
#[cfg(unix)]
use std::cell::RefCell;
#[cfg(unix)]
use std::rc::Rc;

use sb_providers::common::cli_process::*;
// Only the login spawn of `sh` waits.
#[cfg(unix)]
use sb_rt::sleep;

fn options(stdio: SyncStdio, timeout: f64) -> SyncOptions {
    SyncOptions {
        stdio,
        utf8: true,
        shell: None,
        timeout,
    }
}

// runs `sh`, which Windows does not have.
#[cfg(unix)]
#[test]
fn spawn_sync_answers_with_the_status_and_what_was_printed() {
    let result = SystemSpawnSync
        .spawn_sync(
            "sh",
            &["-c", "echo out; exit 3"],
            options(SyncStdio::Output, 10_000.0),
        )
        .unwrap();
    assert_eq!(result.status, Some(3));
    assert_eq!(result.stdout.as_deref(), Some("out\n"));
    assert_eq!(result.error, None);
}

#[test]
fn spawn_sync_answers_with_a_missing_program_as_an_error_in_the_result() {
    let result = SystemSpawnSync
        .spawn_sync(
            "strada-no-such-program",
            &[],
            options(SyncStdio::Ignore, 10_000.0),
        )
        .unwrap();
    assert_eq!(result.status, None);
    let error = result.error.unwrap();
    assert_eq!(error.code.as_deref(), Some("ENOENT"));
    assert_eq!(error.message, "spawnSync strada-no-such-program ENOENT");
}

// runs the Unix program `sleep`.
#[cfg(unix)]
#[test]
fn spawn_sync_ends_a_program_that_outlasts_its_timeout() {
    let result = SystemSpawnSync
        .spawn_sync("sleep", &["30"], options(SyncStdio::Ignore, 200.0))
        .unwrap();
    assert_eq!(result.status, None);
    assert_eq!(result.error.unwrap().code.as_deref(), Some("ETIMEDOUT"));
}

// an `sh` script with a `TERM` trap and a broken pipe.
#[cfg(unix)]
#[test]
fn spawn_sync_keeps_what_was_printed_before_the_timeout_and_then_closes_the_pipes() {
    let printed = "trap 'echo bye; exit 0' TERM; echo early; while :; do sleep 0.05; done";
    let result = SystemSpawnSync
        .spawn_sync("sh", &["-c", printed], options(SyncStdio::Output, 1_000.0))
        .unwrap();
    assert_eq!(result.stdout.as_deref(), Some("early\n"));
    assert_eq!(result.error.unwrap().code.as_deref(), Some("ETIMEDOUT"));
    // The farewell meets a broken pipe, which ends the shell before its `exit 0`.
    assert_ne!(result.status, Some(0));
}

// runs `sh`, which Windows does not have.
#[cfg(unix)]
#[test]
fn spawn_sync_stops_a_program_that_prints_more_than_the_buffer_holds() {
    let endless = "while :; do echo 0123456789012345678901234567890123456789; done";
    let result = SystemSpawnSync
        .spawn_sync("sh", &["-c", endless], options(SyncStdio::Output, 60_000.0))
        .unwrap();
    assert_eq!(result.status, None);
    assert_eq!(result.error.unwrap().code.as_deref(), Some("ENOBUFS"));
}

/// libuv runs a program by `execvp` on Linux, which hands such a script to `sh`.
#[cfg(target_os = "linux")]
#[test]
fn spawn_sync_runs_a_script_without_an_interpreter_line() {
    use std::os::unix::fs::PermissionsExt;
    const NAME: &str = "strada-test-plain-script";
    if std::env::var_os("SB_PLAIN_SCRIPT").is_some() {
        let result = SystemSpawnSync
            .spawn_sync(NAME, &["a"], options(SyncStdio::Output, 10_000.0))
            .unwrap();
        assert_eq!(result.stdout.as_deref(), Some("plain a\n"));
        assert_eq!(result.status, Some(0));
        return;
    }
    // The script is found along `PATH`, which only a process of its own can have changed.
    let dir = sb_replay::TempDir::new().unwrap();
    let script = dir.join(NAME);
    std::fs::write(&script, "echo plain \"$1\"\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", dir.path(), std::env::var("PATH").unwrap());
    let again = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "spawn_sync_runs_a_script_without_an_interpreter_line",
        ])
        .env("PATH", path)
        .env("SB_PLAIN_SCRIPT", "1")
        .output()
        .unwrap();
    assert!(
        again.status.success(),
        "{}",
        String::from_utf8_lossy(&again.stdout)
    );
}

// runs `sh`, which Windows does not have.
#[cfg(unix)]
#[test]
fn login_spawn_reports_both_streams_and_the_exit_code() {
    let events: std::sync::Arc<std::sync::Mutex<Vec<LoginEvent>>> = Default::default();
    let seen = events.clone();
    // Real time: the child is a real process.
    std::thread::spawn(move || {
        sb_rt::run(async move {
            let into: Rc<RefCell<bool>> = Rc::default();
            let done = into.clone();
            let child = SystemLoginSpawn
                .spawn(
                    "sh",
                    &["-c", "echo out; echo err >&2; exit 2"],
                    LoginSpawnOptions {
                        detached: true,
                        shell: false,
                    },
                    Rc::new(move |event| {
                        if matches!(event, LoginEvent::Exit(_)) {
                            *done.borrow_mut() = true;
                        }
                        seen.lock().unwrap().push(event);
                    }),
                )
                .unwrap();
            for _ in 0..1_000 {
                if *into.borrow() {
                    break;
                }
                sleep(10.0).await;
            }
            sleep(50.0).await;
            child.unref();
        })
        .unwrap();
    })
    .join()
    .unwrap();
    let events = events.lock().unwrap();
    let printed = |wanted: OutputStream| -> Vec<u8> {
        events
            .iter()
            .filter_map(|e| match e {
                LoginEvent::Data(stream, bytes) if *stream == wanted => Some(bytes.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    };
    assert_eq!(printed(OutputStream::Stdout), b"out\n");
    assert_eq!(printed(OutputStream::Stderr), b"err\n");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, LoginEvent::Exit(Some(2))))
    );
}
