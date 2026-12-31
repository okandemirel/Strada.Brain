//! `src/utils/execFileNoThrow.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use sb_proc::utils::execFileNoThrow::{ExecFileResult, exec_file_no_throw};
// Unix only: only the `/bin/sh` cases need a folder.
#[cfg(unix)]
use sb_replay::TempDir;

fn run(command: &str, args: &[&str], timeout: Option<f64>, cwd: Option<String>) -> ExecFileResult {
    let command = command.to_owned();
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    sb_rt::run(async move {
        exec_file_no_throw(&command, &args, timeout, None, cwd.as_deref())
            .await
            .unwrap()
    })
    .unwrap()
}

// Unix only: runs a real `/bin/sh -c`.
#[cfg(unix)]
fn sh(script: &str, timeout: Option<f64>, cwd: Option<String>) -> ExecFileResult {
    run("/bin/sh", &["-c", script], timeout, cwd)
}

// Unix only: runs a real `/bin/sh -c`.
#[cfg(unix)]
#[test]
fn carries_the_commands_real_exit_code() {
    let result = sh("exit 42", None, None);
    assert_eq!(result.exit_code, 42);
    assert_eq!(result.timed_out, Some(false));
}

// Unix only: runs a real `/bin/sh -c`.
#[cfg(unix)]
#[test]
fn reports_a_timeout_as_124_and_says_so() {
    let result = sh("exec sleep 10", Some(200.0), None);
    assert_eq!(result.exit_code, 124);
    assert_eq!(result.timed_out, Some(true));
}

// Unix only: runs a real `/bin/sh -c`.
#[cfg(unix)]
#[test]
fn reports_success_as_0() {
    let result = sh("printf ok", None, None);
    assert_eq!(result.exit_code, 0);
    assert_eq!(result.stdout.to_utf8().unwrap(), "ok");
    assert_eq!(result.timed_out, Some(false));
}

#[test]
fn reports_a_missing_binary_as_127() {
    assert_eq!(
        run("strada-no-such-binary-xyz", &[], None, None).exit_code,
        127
    );
}

// Unix only: runs a real `/bin/sh -c`.
#[cfg(unix)]
#[test]
fn runs_in_the_given_working_directory() {
    let dir = TempDir::new().unwrap();
    let result = sh("pwd -P", None, Some(dir.path()));
    assert_eq!(
        result.stdout.to_utf8().unwrap(),
        format!("{}\n", dir.path())
    );
}
