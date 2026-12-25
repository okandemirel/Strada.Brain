//! `local-model-runner.test.ts`, CMP-19: the real spawn, against a real `sh`.

#![cfg(unix)]
#![allow(clippy::unwrap_used)]

mod local_common;

use std::process::Command;

use local_common::{Dir, environment, run, said, text};
use sb_unity::assets_local::local_model_runner::{SpawnOpts, default_spawn};

/// Alive and not a zombie waiting to be reaped.
fn running(pid: u32) -> bool {
    let out = Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let state = String::from_utf8_lossy(&out.stdout);
    let state = state.trim();
    !state.is_empty() && !state.starts_with('Z')
}

fn sh(script: &str, timeout_ms: f64) -> (String, Vec<String>, SpawnOpts) {
    (
        "sh".to_owned(),
        vec!["-c".to_owned(), script.to_owned()],
        SpawnOpts {
            timeout_ms,
            env: None,
        },
    )
}

#[test]
fn kills_what_the_child_started_not_just_the_child() {
    let scratch = Dir::new("lmr-tree");
    environment(&scratch.0, &scratch.0, &[]);
    let pid_file = scratch.path("grandchild.pid");
    let script = format!("sleep 30 & echo $! > \"{pid_file}\"; wait");
    run(async move {
        let (cmd, args, opts) = sh(&script, 400.0);
        let result = default_spawn()(cmd, args, opts).await.unwrap();
        assert_eq!(result.code, -1);
        assert!(
            result.stderr.contains("killed by SIGTERM after 400 ms"),
            "{}",
            result.stderr
        );
        let grandchild: u32 = text(&pid_file).trim().parse().unwrap();
        assert!(grandchild > 0);
        for _ in 0..200 {
            if !running(grandchild) {
                break;
            }
            sb_rt::sleep(25.0).await;
        }
        assert!(!running(grandchild));
    });
}

#[test]
fn a_run_that_finishes_in_time_keeps_its_exit_code_and_output() {
    let scratch = Dir::new("lmr-tree");
    environment(&scratch.0, &scratch.0, &[]);
    let missing = scratch.path("no-such-interpreter-cmp19");
    run(async move {
        let (cmd, args, opts) = sh("printf 'WROTE x'; exit 3", 10_000.0);
        let ok = default_spawn()(cmd, args, opts).await.unwrap();
        assert_eq!(ok, said(3, "WROTE x", ""));
        let opts = SpawnOpts {
            timeout_ms: 10_000.0,
            env: None,
        };
        let missing = default_spawn()(missing, Vec::new(), opts).await.unwrap();
        assert_eq!(missing.code, -1);
        assert!(missing.stderr.contains("ENOENT"), "{}", missing.stderr);
    });
}
