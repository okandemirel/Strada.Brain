//! `core/auto-updater-spawn.test.ts`: real `node` processes under the real deadline.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod updater_common;

use std::rc::Rc;

use sb_app::core::auto_updater::{SpawnWithTimeoutOptions, spawn_with_timeout};
use sb_proc::host::SystemHost;
use sb_replay::TempDir;
use updater_common::*;

async fn node(script: &str, timeout_ms: f64, kill_grace_ms: Option<f64>) -> Result<String, String> {
    spawn_with_timeout(
        Rc::new(SystemHost::default()),
        &env(&[]),
        "node",
        &["-e".to_owned(), script.to_owned()],
        timeout_ms,
        None,
        SpawnWithTimeoutOptions {
            kill_grace_ms,
            platform: None,
        },
    )
    .await
    .map_err(|e| e.to_string())
}

#[cfg(unix)]
#[test]
fn rejects_a_timed_out_command_only_after_it_has_exited_even_when_it_ignores_sigterm() {
    let dir = TempDir::new().unwrap();
    run(async move {
        let pid_file = dir.join("pid");
        // Ignores SIGTERM like a busy npm can, then idles until killed.
        let script = format!(
            "process.on(\"SIGTERM\", () => {{}});\
             process.getBuiltinModule(\"node:fs\").writeFileSync({pid_file:?}, String(process.pid));\
             setInterval(() => {{}}, 1000);"
        );

        let outcome = node(&script, 3_000.0, Some(300.0)).await.unwrap_err();

        assert!(outcome.contains("Command timed out"), "{outcome}");
        let pid: f64 = read(&pid_file).parse().unwrap();
        // At the moment the caller is told "timed out", the command is gone.
        assert!(!sb_log::node_process::process_is_alive(pid));
    });
}

#[test]
fn still_returns_stdout_of_a_command_that_finishes_in_time() {
    run(async {
        let out = node("process.stdout.write('ok')", 10_000.0, None).await;
        assert_eq!(out, Ok("ok".to_owned()));
    });
}

#[test]
fn reports_a_non_zero_exit_with_its_stderr() {
    run(async {
        let script = "process.stderr.write('bad'); process.exit(3)";
        let message = node(script, 10_000.0, None).await.unwrap_err();
        assert!(message.contains("exited with code 3: bad"), "{message}");
    });
}

#[test]
fn keeps_the_end_of_stdout_too_where_tsc_writes_its_diagnostics() {
    run(async {
        let script = "process.stdout.write('src/App.tsx(1,32): error TS2307: Cannot find module \\'react\\'\\n');\
                      process.stderr.write('[strada] Portal build FAILED.\\n'); process.exit(2)";
        let message = node(script, 10_000.0, None).await.unwrap_err();
        assert!(
            message.contains("exited with code 2: [strada] Portal build FAILED"),
            "{message}"
        );
        assert!(message.contains("error TS2307: Cannot find module 'react'"));
    });
}

#[cfg(unix)]
#[test]
fn a_timed_out_command_says_what_budget_it_had_and_what_it_printed_last() {
    run(async {
        let script = "process.stdout.write('transforming (1200) src/App.tsx\\n'); setInterval(() => {}, 1000);";
        let message = node(script, 2_000.0, Some(300.0)).await.unwrap_err();
        assert!(message.contains("Command timed out after 2 s"), "{message}");
        assert!(message.contains("transforming (1200) src/App.tsx"));
    });
}
