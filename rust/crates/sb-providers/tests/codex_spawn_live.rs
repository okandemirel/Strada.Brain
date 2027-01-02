//! The Codex spawner and the original's on the same children, on whatever system this is. Every
//! child is `node` or a program that does not start; none is `codex`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use sb_js::json::{self, Value};
use sb_proc::host::SystemHost;
use sb_providers::agents::review::codex_second_opinion::{CodexSpawnOptions, make_codex_spawn};
use sb_providers::common::cli_process::SystemSpawnSync;
use sb_replay::{TempDir, object};

struct Run {
    command: String,
    args: Vec<String>,
    cwd: String,
    timeout_ms: f64,
}

/// What the original says of the runs.
fn original(runs: &[Run]) -> Vec<Value> {
    let mut child = Command::new("node")
        .args(["--no-deprecation", "--import", "tsx"])
        .arg("rust/fixtures/sb-providers/W3-PRV4/codex-spawn-live.ts")
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let list = |items: Vec<Value>| Value::Array(items);
    let given = list(
        runs.iter()
            .map(|run| {
                list(vec![
                    Value::from(run.command.as_str()),
                    list(run.args.iter().map(|a| Value::from(a.as_str())).collect()),
                    Value::from(run.cwd.as_str()),
                    Value::Number(run.timeout_ms),
                ])
            })
            .collect(),
    );
    let given = json::stringify(&given).unwrap().to_string();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(given.as_bytes()).unwrap();
    drop(stdin);
    let said = child.wait_with_output().unwrap();
    assert!(said.status.success());
    let said = json::parse(&String::from_utf8(said.stdout).unwrap()).unwrap();
    said.as_array().unwrap().to_vec()
}

fn port(run: &Run) -> Value {
    let got = Arc::new(Mutex::new(None));
    let keep = got.clone();
    let command = run.command.clone();
    let args = run.args.iter().map(|a| a.as_str().into()).collect();
    let options = CodexSpawnOptions {
        cwd: run.cwd.clone(),
        timeout_ms: run.timeout_ms,
    };
    common::isolated_real(move || async move {
        let host = Rc::new(SystemHost::default());
        let spawn = make_codex_spawn(Some(&command), host, Rc::new(SystemSpawnSync));
        *keep.lock().unwrap() = Some(match spawn(args, options).await {
            Ok(run) => object([
                (
                    "code",
                    run.code.map_or(Value::Null, |c| Value::Number(c as f64)),
                ),
                ("stdout", Value::from(run.stdout.as_str())),
                ("stderr", Value::from(run.stderr.as_str())),
                ("timedOut", Value::Bool(run.timed_out)),
            ]),
            Err(error) => object([("refused", Value::from(error.to_string().as_str()))]),
        });
    });
    got.lock().unwrap().take().unwrap()
}

#[test]
fn every_child_ends_as_it_does_for_the_original() {
    let temp = TempDir::new().unwrap();
    let cwd = temp.path();
    let node = |script: &str, more: &[&str]| Run {
        command: "node".to_owned(),
        args: ["-e", script]
            .iter()
            .chain(more)
            .map(|&a| a.to_owned())
            .collect(),
        cwd: cwd.clone(),
        timeout_ms: 60_000.0,
    };
    let program = |command: String| Run {
        command,
        ..node("0", &[])
    };
    let script = temp.join("invented.cmd");
    std::fs::write(&script, "@exit /b 0\r\n").unwrap();
    let runs = [
        node(
            "process.stdout.write('out'); process.stderr.write('err'); process.exitCode = 7",
            &[],
        ),
        node("process.exit(-1)", &[]),
        node(
            "process.stdout.write(JSON.stringify(process.argv.slice(1)))",
            &[
                "a \"quoted\" b",
                r"C:\ends in\",
                "",
                "é😀",
                r#"\\"x\\\""#,
                "%PATH%^&",
            ],
        ),
        // One letter in two writes: each chunk is read by itself.
        node(
            "process.stdout.write(Buffer.from([0xc3])); \
             setTimeout(() => process.stdout.write(Buffer.from([0xa9])), 1500)",
            &[],
        ),
        // A descendant holds the pipes past the deadline.
        Run {
            timeout_ms: 5_000.0,
            ..node(
                "require('child_process').spawn(process.execPath, \
                 ['-e', 'setTimeout(() => {}, 20000)'], { stdio: 'inherit' }); \
                 process.stdout.write('held'); process.stderr.write('too')",
                &[],
            )
        },
        program("strada-invented-program".to_owned()),
        program(script.clone()),
        Run {
            cwd: temp.join("no-such-folder"),
            ..node("0", &[])
        },
        // A file where the working folder goes.
        Run {
            cwd: script,
            ..node("0", &[])
        },
    ];
    let expected = original(&runs);
    assert_eq!(expected.len(), runs.len());
    for (run, expected) in runs.iter().zip(expected) {
        assert_eq!(port(run), expected, "{} {:?}", run.command, run.args);
    }
}
