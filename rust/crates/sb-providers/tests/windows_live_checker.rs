//! A real child through the Codex spawner on Windows: its two streams, its exit code, and the
//! deadline that ends one which sleeps. The Unix cases run `bash` (`w3_prv4_codex_test.rs`).
#![cfg(windows)]
// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sb_proc::host::SystemHost;
use sb_providers::agents::review::codex_second_opinion::{
    CodexRun, CodexSpawnOptions, make_codex_spawn,
};
use sb_providers::common::cli_process::SystemSpawnSync;

/// `node -e <script>` through the spawner, with this deadline.
fn node(script: String, timeout_ms: f64) -> CodexRun {
    let got = Arc::new(Mutex::new(None));
    let keep = got.clone();
    common::isolated_real(move || async move {
        let spawn = make_codex_spawn(
            Some("node"),
            Rc::new(SystemHost::default()),
            Rc::new(SystemSpawnSync),
        );
        let options = CodexSpawnOptions {
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
            timeout_ms,
        };
        let args = vec!["-e".into(), script.as_str().into()];
        *keep.lock().unwrap() = Some(spawn(args, options).await.unwrap());
    });
    got.lock().unwrap().take().unwrap()
}

#[test]
fn a_real_child_is_read_on_both_streams_and_by_its_exit_code() {
    let run = node(
        "process.stdout.write('out \u{e9}\\n'); process.stderr.write('err\\n'); \
         process.exitCode = 3"
            .to_owned(),
        60_000.0,
    );
    assert_eq!(run.code, Some(3), "{run:?}");
    assert_eq!(run.stdout, "out \u{e9}\n");
    assert_eq!(run.stderr, "err\n");
    assert!(!run.timed_out);
}

#[test]
fn the_deadline_ends_a_child_which_sleeps() {
    let temp = sb_replay::TempDir::new().unwrap();
    let marker = temp.join("woke").replace('\\', "/");
    let started = Instant::now();
    let run = node(
        format!(
            "process.stdout.write('asleep'); \
             setTimeout(() => require('fs').writeFileSync('{marker}', ''), 15000)"
        ),
        5_000.0,
    );
    assert!(run.timed_out, "{run:?}");
    assert_eq!(run.code, None);
    assert_eq!(run.stdout, "asleep");
    assert!(started.elapsed() < Duration::from_secs(14), "{run:?}");
    // A child that lived on would have written by now.
    std::thread::sleep(Duration::from_secs(20).saturating_sub(started.elapsed()));
    assert!(!Path::new(&marker).exists(), "the child was not ended");
}
