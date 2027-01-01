//! `spawn` on the machine, on Windows: what the recorded scenarios take from POSIX commands.
//! The quoting is read back through `node`, which splits a command line as other programs do.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]
#![cfg(windows)]

use sb_proc::utils::execFileNoThrow::exec_file_no_throw;
use sb_proc::utils::process_runner::{RunOptions, run_process};

fn command(command: &str, args: &[&str], timeout_ms: f64) -> RunOptions {
    RunOptions {
        command: command.to_owned(),
        args: args.iter().map(|&arg| arg.to_owned()).collect(),
        cwd: std::env::temp_dir().to_string_lossy().into_owned(),
        timeout_ms,
        env: None,
        max_output: None,
        signal: None,
    }
}

#[test]
fn every_argument_arrives_as_it_was_given() {
    let given = [
        "",
        "plain",
        "a b",
        "tab\there",
        "\"",
        "a\"b",
        "a\\\"b",
        "back\\slash",
        "end\\",
        "end space\\",
        "%PATH%",
        "^&|<>",
        "é 😀",
    ];
    let mut args = vec![
        "-e",
        "process.stdout.write(JSON.stringify(process.argv.slice(1)))",
        "--",
    ];
    args.extend(given);
    sb_rt::run(async move {
        let result = run_process(command("node", &args, 60_000.0)).await.unwrap();
        assert_eq!(result.exit_code, 0, "{}", result.stderr);
        let read = sb_js::json::parse(&result.stdout).unwrap();
        let written = sb_js::json::Value::from(given.map(sb_js::json::Value::from).to_vec());
        assert_eq!(read, written);
    })
    .unwrap();
}

#[test]
fn an_exit_code_a_missing_program_and_a_script_without_a_shell() {
    sb_rt::run(async {
        let exit = run_process(command("cmd", &["/d", "/c", "exit 3"], 60_000.0))
            .await
            .unwrap();
        assert_eq!(exit.exit_code, 3);
        let missing = exec_file_no_throw("strada-no-such-binary-xyz", &[], None, None, None)
            .await
            .unwrap();
        assert_eq!(missing.exit_code, 127);
        assert_eq!(
            missing.stderr.to_string_lossy(),
            "spawn strada-no-such-binary-xyz ENOENT"
        );
        // Node starts no script without a shell, whether or not it is there.
        let script = run_process(command("some.cmd", &[], 60_000.0)).await;
        assert_eq!(script.unwrap_err().to_string(), "spawn EINVAL");
    })
    .unwrap();
}

#[test]
fn the_child_has_the_variables_it_was_given_and_those_windows_needs() {
    sb_rt::run(async {
        let env = vec![("SB_GIVEN".to_owned(), Some("yes".to_owned()))];
        let result = run_process(RunOptions {
            env: Some(env),
            ..command("cmd", &["/d", "/c", "set"], 60_000.0)
        })
        .await
        .unwrap();
        let lines: Vec<&str> = result.stdout.lines().collect();
        assert!(lines.contains(&"SB_GIVEN=yes"), "{}", result.stdout);
        let has = |name: &str| {
            lines.iter().any(|line| {
                line.split_once('=')
                    .is_some_and(|(key, _)| key.eq_ignore_ascii_case(name))
            })
        };
        assert!(has("SYSTEMROOT") && has("PATH"), "{}", result.stdout);
    })
    .unwrap();
}

#[test]
fn a_timeout_ends_the_command_and_what_it_started() {
    sb_rt::run(async {
        // The inner `ping` holds the pipe: only the end of the whole tree lets the run return
        // before the ping wrote all its answers.
        let result = run_process(command(
            "cmd",
            &["/d", "/c", "ping -n 40 127.0.0.1"],
            2_000.0,
        ))
        .await
        .unwrap();
        assert!(result.timed_out);
        assert_eq!(result.exit_code, 124);
        let answers = result.stdout.matches("127.0.0.1").count();
        assert!(answers < 30, "the ping went on: {}", result.stdout);
    })
    .unwrap();
}
