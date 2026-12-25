//! Seeded random inputs drawn after the port was written, as `record-heldout.ts` recorded them
//! from the original: the shell judgement and path guards, and sequences of the three tools.
//! No generated command runs: the signal is aborted before `shell_exec` could start one.

// Test code may unwrap. The answers of a case-telling disk, so Linux only.
#![allow(clippy::unwrap_used)]
#![cfg(target_os = "linux")]

mod w6t2_shell_support;

use std::fs;
use std::path::Path;

use sb_contracts::agents::tools::tool_core_interface::{IToolBase, ToolContext};
use sb_js::json::Value;
use sb_js::{JsString, path};
use sb_replay::{Case, Outcome, assert_replay};
use sb_tools::agents::tools::shell_exec::{
    SensitiveScanOptions, ShellExecTool, predicate_exit_codes, sensitive_command_paths,
};
use w6t2_shell_support::{TestHost, World, get, object, result_value, text, walk};

fn thrown(name: &str, message: &str) -> Value {
    object(vec![(
        "thrown",
        object(vec![("name", text(name)), ("message", text(message))]),
    )])
}

/// The folder every line is judged in, as the recording builds it.
fn folder() -> World {
    let world = World::new();
    for file in [
        ".env",
        "Keys/server.pem",
        ".git/config",
        ".ssh/known",
        "sub/a.cs",
        "sub/b.json",
        "README.md",
        "a b",
    ] {
        world.write(file, "x");
    }
    std::os::unix::fs::symlink("sub", world.at("linked")).unwrap();
    let ssh = path::join(&[&world.base, "home", ".ssh"]);
    fs::create_dir_all(&ssh).unwrap();
    fs::write(path::join(&[&ssh, "id_rsa"]), "x").unwrap();
    world
}

/// The command with its lone surrogates stood in for, and the way back.
fn carried(command: &JsString) -> (String, Vec<u16>) {
    let lone: Vec<u16> = char::decode_utf16(command.units().iter().copied())
        .filter_map(|r| r.err().map(|e| e.unpaired_surrogate()))
        .collect();
    let text = char::decode_utf16(command.units().iter().copied())
        .map(|r| match r {
            Ok(c) => c,
            Err(e) => char::from_u32(0xF700 + u32::from(e.unpaired_surrogate() - 0xD800)).unwrap(),
        })
        .collect();
    (text, lone)
}

fn restore(text: &str, lone: &[u16]) -> JsString {
    JsString::from_units(
        text.encode_utf16()
            .map(|u| {
                lone.iter()
                    .copied()
                    .find(|&l| u32::from(u) == 0xF700 + u32::from(l - 0xD800))
                    .unwrap_or(u)
            })
            .collect(),
    )
}

fn judge(world: &World, command: &JsString, cmd: bool) -> Value {
    let env: Vec<(String, String)> = [
        ("HOME", format!("{}/home", world.base)),
        ("KEY", world.at("Keys/server.pem")),
        ("WORDS", "a .env".to_owned()),
        ("GLOB", "Keys/*".to_owned()),
        ("EMPTY", String::new()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    let (line, lone) = carried(command);
    let options = SensitiveScanOptions {
        env: env.clone(),
        home: Some(format!("{}/home", world.base)),
        cmd: Some(cmd),
        glob_entry_budget: None,
    };
    let scan = match sensitive_command_paths(&line, &world.root, &options) {
        Ok(hits) => Value::Array(
            hits.iter()
                .map(|h| Value::String(restore(h, &lone)))
                .collect(),
        ),
        Err(e) => thrown(&format!("{:?}", e.kind), &e.message),
    };
    let predicate = match predicate_exit_codes(&line) {
        Ok(codes) => Value::Array(
            codes
                .into_iter()
                .map(|c| Value::Number(f64::from(c)))
                .collect(),
        ),
        Err(e) => thrown(&format!("{:?}", e.kind), &e.message),
    };
    let mut process = vec![("PATH".to_owned(), format!("{}/nowhere", world.base))];
    process.extend(env);
    let host = TestHost::new(process);
    let root = world.root.clone();
    let mut input = sb_js::json::Object::new();
    input.insert("command", Value::String(command.clone()));
    let spawned = host.clone();
    let exec = sb_rt::run(async move {
        let controller = sb_rt::AbortController::new();
        controller.abort(sb_rt::AbortReason::Aborted);
        let context = ToolContext {
            project_path: root.clone(),
            working_directory: root,
            signal: Some(controller.signal().clone()),
            ..ToolContext::default()
        };
        match ShellExecTool::with_host(spawned)
            .execute(input, context)
            .await
        {
            Ok(result) => result_value(result),
            Err(e) => thrown(&e.name, &e.message),
        }
    })
    .unwrap();
    assert_eq!(host.spawns.get(), 0, "a generated command reached spawn");
    walk(
        &object(vec![
            ("scan", scan),
            ("predicate", predicate),
            ("exec", exec),
        ]),
        &|s| world.mask(s),
    )
}

fn replay(file: &Path) {
    let world = folder();
    let report = assert_replay(file, |case: &Case| match case.op.as_str() {
        "judge" => {
            let Some(Value::String(command)) = get(&case.input, "command") else {
                panic!("no command");
            };
            let cmd = matches!(get(&case.input, "cmd"), Some(Value::Bool(true)));
            Outcome::ok(judge(&world, command, cmd))
        }
        "run" => Outcome::ok(sb_rt::run(w6t2_shell_support::run(case.input.clone())).unwrap()),
        other => panic!("no op {other}"),
    });
    assert!(report.total > 0, "no cases in {}", file.display());
}

/// `SB_W6T2_HELDOUT` names another recording, drawn with another seed.
#[test]
fn held_out_cases_replay() {
    let committed = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-tools/W6-TOOL2/shell-dotnet/heldout.json"
    );
    let file = std::env::var("SB_W6T2_HELDOUT").unwrap_or_else(|_| committed.to_owned());
    replay(Path::new(&file));
}
