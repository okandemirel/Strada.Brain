//! `src/utils/process-runner.test.ts`. The original runs `node -e`; a shell prints the same.

// Test code may unwrap.
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

// Unix only: only the shell cases are timed.
#[cfg(unix)]
use std::time::Instant;

use sb_proc::utils::process_runner::{RunOptions, RunResult, run_process};
use sb_replay::TempDir;
use sb_rt::{AbortController, AbortReason};

fn options(command: &str, args: &[&str], timeout_ms: f64) -> RunOptions {
    RunOptions {
        command: command.to_owned(),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        cwd: std::env::current_dir()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        timeout_ms,
        env: None,
        max_output: None,
        signal: None,
    }
}

fn sh(script: &str, timeout_ms: f64) -> RunOptions {
    options("/bin/sh", &["-c", script], timeout_ms)
}

fn run(options: RunOptions) -> RunResult {
    sb_rt::run(async move { run_process(options).await.unwrap() }).unwrap()
}

// Unix only: runs a real `/bin/bash` pipeline.
#[cfg(unix)]
#[test]
fn stops_waiting_for_a_grandchild_holding_the_pipe_open() {
    let started = Instant::now();
    let result = run(options("/bin/bash", &["-c", "sleep 30 | cat"], 500.0));
    assert!(result.timed_out);
    assert!(started.elapsed().as_millis() < 4000);
}

// Unix only: mode bit, `#!/bin/bash` script and `pgrep`.
#[cfg(unix)]
#[test]
fn leaves_nothing_of_the_command_running() {
    let dir = TempDir::new().unwrap();
    let marker = format!("strada-probe-{}-{}", std::process::id(), line!());
    let sleeper = dir.join(&format!("{marker}.sh"));
    std::fs::write(&sleeper, "#!/bin/bash\nsleep 25\n").unwrap();
    std::fs::set_permissions(
        &sleeper,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();

    run(options(
        "/bin/bash",
        &["-c", &format!("{sleeper} | cat")],
        500.0,
    ));
    let survivors = run(options(
        "/bin/bash",
        &["-c", &format!("pgrep -f \"[s]{}\" | wc -l", &marker[1..])],
        5000.0,
    ));
    assert_eq!(survivors.stdout.trim(), "0");
}

// Unix only: runs a real `/bin/sh -c`.
#[cfg(unix)]
#[test]
fn still_reports_an_ordinary_command_normally() {
    let result = run(sh("echo hello", 5000.0));
    assert_eq!(result.stdout.trim(), "hello");
    assert!(!result.timed_out);
    assert_eq!(result.exit_code, 0);
}

// Unix only: runs a real `/bin/sh -c`.
#[cfg(unix)]
#[test]
fn carries_a_failing_commands_exit_code() {
    let result = run(sh("exit 3", 5000.0));
    assert_eq!(result.exit_code, 3);
    assert!(!result.timed_out);
}

// Unix only: a shell `trap` on SIGTERM.
#[cfg(unix)]
#[test]
fn reports_a_timeout_as_exit_code_124_even_when_the_killed_command_exits_with_a_code_of_its_own() {
    let result = run(sh(
        "trap 'exit 1' TERM; echo ready; while :; do sleep 0.1; done",
        1500.0,
    ));
    assert!(result.stdout.contains("ready"));
    assert!(result.timed_out);
    assert_eq!(result.exit_code, 124);
}

// Unix only: the grandchild leaves the process group with `setsid`.
#[cfg(unix)]
#[test]
fn answers_anyway_rather_than_waiting_on_the_pipe() {
    let started = Instant::now();
    let result = run(options(
        "/bin/bash",
        &[
            "-c",
            "python3 -c \"import os,time; os.setsid(); time.sleep(30)\" ; true",
        ],
        500.0,
    ));
    assert!(result.timed_out);
    assert_eq!(result.exit_code, 124);
    let elapsed = started.elapsed().as_millis();
    assert!(elapsed < 12_000, "waited for the escaped process");
    assert!(
        elapsed > 5000,
        "returned before the backstop could have fired"
    );
}

/// 1000 lines of `LINE nnnn ` and 56 x's: 67 characters each.
// Unix only: `/bin/sh` running `awk`.
#[cfg(unix)]
fn lines(to: &str) -> RunOptions {
    sh(
        &format!(
            "awk 'BEGIN {{ x = sprintf(\"%56s\", \"\"); gsub(/ /, \"x\", x); \
             for (i = 1; i <= 1000; i++) printf \"LINE %04d %s\\n\", i, x }}' {to}"
        ),
        60_000.0,
    )
}

/// The marker's four numbers, and where it starts and ends.
// Unix only: reads the output of the `/bin/sh` cases only.
#[cfg(unix)]
fn marker(text: &str, stream: &str) -> ([usize; 4], usize, usize) {
    let start = text.find("\n[… ").expect("no truncation marker");
    let end = start + text[start..].find("…]\n").unwrap() + "…]\n".len();
    let line = &text[start..end];
    assert!(line.contains(&format!(
        "characters of {stream} omitted from the MIDDLE by the"
    )));
    let numbers: Vec<usize> = line
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|n| n.parse().ok())
        .collect();
    (numbers.try_into().unwrap(), start, end)
}

// Unix only: `/bin/sh` running `awk`.
#[cfg(unix)]
#[test]
fn keeps_the_head_and_the_tail_and_marks_and_counts_the_dropped_middle() {
    let mut all = lines("");
    all.max_output = Some(1_000_000.0);
    let full = run(all);
    assert_eq!(full.stdout_dropped, 0);
    assert!(full.stdout.contains("LINE 0001"));

    let capped = run(lines(""));
    assert!(capped.stdout.starts_with("LINE 0001"));
    assert!(capped.stdout.contains("LINE 1000"));
    assert!(!capped.stdout.contains("LINE 0500"));
    assert!(capped.stdout_dropped > 0);
    let ([dropped, cap, first, last], start, end) = marker(&capped.stdout, "stdout");
    assert_eq!(dropped, capped.stdout_dropped);
    assert_eq!(cap, 16_384);
    assert_eq!(first + last, 16_384);
    assert_eq!(&capped.stdout[..start], &full.stdout[..first]);
    assert_eq!(
        &capped.stdout[end..],
        &full.stdout[full.stdout.len() - last..]
    );
    assert_eq!(first + last + dropped, full.stdout.len());
    assert_eq!(capped.stderr_dropped, 0);
}

// Unix only: `/bin/sh` running `awk`.
#[cfg(unix)]
#[test]
fn applies_the_same_to_stderr() {
    let result = run(lines(">&2"));
    assert!(result.stderr_dropped > 0);
    marker(&result.stderr, "stderr");
    assert!(result.stderr.starts_with("LINE 0001"));
    assert!(result.stderr.contains("LINE 1000"));
    assert_eq!(result.stdout, "");
    assert_eq!(result.stdout_dropped, 0);
}

// Unix only: runs a real `/bin/sh -c`.
#[cfg(unix)]
#[test]
fn decodes_a_multi_byte_character_split_across_two_reads() {
    let result = run(sh("printf '\\305'; sleep 0.15; printf '\\237'", 10_000.0));
    assert_eq!(result.exit_code, 0);
    assert_eq!(result.stdout, "ş");
}

// Unix only: runs a real `/bin/sh -c`.
#[cfg(unix)]
#[test]
fn never_cuts_an_astral_character_in_half_at_the_capture_limit() {
    let mut o = sh(
        &format!("printf '{}'", "\\360\\237\\230\\200".repeat(20)),
        10_000.0,
    );
    o.max_output = Some(10.0);
    let result = run(o);
    assert_eq!(result.exit_code, 0);
    assert!(result.stdout_dropped > 0);
    // A lone half would have turned into a replacement character.
    assert!(!result.stdout.contains('\u{FFFD}'));
    assert!(result.stdout.starts_with("😀😀"));
    assert!(result.stdout.ends_with("😀😀"));
}

// Unix only: runs a real `/bin/sh -c`.
#[cfg(unix)]
#[test]
fn leaves_output_within_the_cap_untouched_and_unmarked() {
    let result = run(sh("echo hello", 5000.0));
    assert_eq!(result.stdout, "hello\n");
    assert_eq!(result.stdout_dropped, 0);
    assert_eq!(result.stderr_dropped, 0);
}

// Unix only: `/bin/sh`, and signal 0 to look for the process.
#[cfg(unix)]
#[test]
fn a_cancelled_command_is_killed_and_reported_as_cancelled_rather_than_as_a_timeout() {
    let dir = TempDir::new().unwrap();
    let pid_file = dir.join("pid");
    let script = format!("echo $$ > {pid_file}; exec sleep 30");
    let controller = AbortController::new();
    let mut o = sh(&script, 15_000.0);
    o.signal = Some(controller.signal().clone());
    let waited = pid_file.clone();
    let result = sb_rt::run(async move {
        let running = run_process(o);
        let deadline = Instant::now();
        while std::fs::read_to_string(&waited).map_or(true, |t| !t.ends_with('\n')) {
            assert!(deadline.elapsed().as_secs() < 10);
            sb_rt::sleep(20.0).await;
        }
        controller.abort(AbortReason::Aborted);
        running.await.unwrap()
    })
    .unwrap();

    assert!(result.cancelled);
    assert!(!result.timed_out);
    assert_eq!(result.exit_code, 130);
    assert!(result.stderr.contains("cancelled"));
    let pid: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: signal 0 delivers nothing.
    #[allow(unsafe_code)]
    let alive = unsafe { libc::kill(pid, 0) == 0 };
    assert!(!alive);
}

#[test]
fn is_never_started_when_the_run_is_already_cancelled() {
    let dir = TempDir::new().unwrap();
    let pid_file = dir.join("pid");
    let controller = AbortController::new();
    controller.abort(AbortReason::Aborted);
    let mut o = sh(&format!("echo ran > {pid_file}"), 15_000.0);
    o.signal = Some(controller.signal().clone());
    let result = run(o);
    assert!(result.cancelled);
    assert!(!std::path::Path::new(&pid_file).exists());
}
