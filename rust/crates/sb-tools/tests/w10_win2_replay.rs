//! The checker's recorded inputs where Windows differs (`fixtures/sb-tools/W10-WIN2`): paths of
//! the file tools, command lines as the shell guard reads them, and lines that run.
//!
//! Many answers turn on the letter case of names and on the system's shell, as Linux and Windows
//! each have them; macOS, which tells no `a` from `A`, has no recording.
#![cfg(not(target_os = "macos"))]
// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::fs;
use std::path::Path;

use common::{Places, get, get_str, object, run as call, text};
use sb_contracts::agents::tools::tool_core_interface::{IToolBase, ToolContext};
use sb_js::json::{Object, Value, parse, stringify};
use sb_js::path;
use sb_replay::{Case, Outcome, assert_replay};
use sb_tools::agents::tools::shell_exec::{ShellExecTool, predicate_exit_codes};
use sb_tools::agents::tools::shell_sensitive_paths::{
    SensitiveScanOptions, sensitive_command_paths,
};

/// The recorder's `maskDir`: only the folder itself is named, in each way Windows spells it; what
/// follows it stays as it was written.
fn mask_dir(text: &str, dir: &str, token: &str) -> String {
    if !cfg!(windows) {
        return text.replace(dir, token);
    }
    let in_json = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let (drive, rest) = dir.split_at(1);
    [drive.to_ascii_uppercase(), drive.to_ascii_lowercase()]
        .iter()
        .map(|drive| format!("{drive}{rest}"))
        .flat_map(|d| {
            let once = in_json(&d);
            [in_json(&once), once, d.replace('\\', "/"), d]
        })
        .fold(text.to_owned(), |text, spelled| {
            text.replace(&spelled, token)
        })
}

/// The folder the command lines are judged and run in, as `record.ts` builds it.
fn project() -> (sb_replay::TempDir, Places) {
    let temp = sb_replay::TempDir::new().unwrap();
    let base = temp.path();
    let root = path::join(&[&base, "project"]);
    for file in [
        ".env",
        "Keys/server.pem",
        ".git/config",
        "sub/a.cs",
        "sub/.env",
        "sub/deep/n.txt",
        "README.md",
        "a b/n.txt",
        "../home/x",
    ] {
        let at = path::join(&[&root, file]);
        fs::create_dir_all(path::dirname(&at)).unwrap();
        fs::write(at, "x\n").unwrap();
    }
    (temp, Places { root, base })
}

fn line(places: &Places, input: &Value) -> Outcome {
    let here = places.unmask(input);
    let command = get_str(&here, "line").unwrap();
    let cwd = match get_str(input, "cwd").as_deref() {
        Some("$T") => places.root.clone(),
        _ => path::join(&[&places.root, "sub"]),
    };
    let env = get(&here, "env").and_then(Value::as_object).unwrap();
    let options = SensitiveScanOptions {
        env: env
            .iter()
            .map(|(k, v)| (k.to_string(), v.as_str().unwrap().to_string_lossy()))
            .collect(),
        ..SensitiveScanOptions::default()
    };
    let thrown = |e: sb_js::JsError| Outcome::error(format!("{:?}", e.kind), e.message.to_string());
    let names = match sensitive_command_paths(&command, &cwd, &options) {
        Ok(names) => names,
        Err(e) => return thrown(e),
    };
    let codes = match predicate_exit_codes(&command) {
        Ok(codes) => codes,
        Err(e) => return thrown(e),
    };
    Outcome::ok(masked(
        places,
        &object(vec![
            ("names", Value::Array(names.iter().map(text).collect())),
            (
                "codes",
                Value::Array(codes.iter().map(|c| Value::Number(*c as f64)).collect()),
            ),
        ]),
    ))
}

/// `maskDir` of the two folders, innermost first: cmd.exe and Node may spell them with `/`.
fn masked(places: &Places, value: &Value) -> Value {
    match value {
        Value::String(s) => {
            let inner = mask_dir(&s.to_string_lossy(), &places.root, "$T");
            let drive = places.drive();
            text(
                mask_dir(&inner, &places.base, "$B")
                    .replace(&format!("{drive}Docs"), "$V:Docs")
                    .replace(&format!("{drive}sub"), "$V:sub"),
            )
        }
        Value::Array(all) => Value::Array(all.iter().map(|v| masked(places, v)).collect()),
        Value::Object(all) => {
            let mut out = Object::new();
            for (k, v) in all.iter() {
                out.insert(k.clone(), masked(places, v));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// The time a run took, and what the recorder wrote in its place.
fn timeless(result: &Value) -> Value {
    let mut out = stringify(result).unwrap();
    for (pattern, zero) in [
        (r"Duration: \d+ms", "Duration: 0ms"),
        (r#""durationMs":\d+"#, "\"durationMs\":0"),
        (r"elapsed: \d+ms", "elapsed: 0ms"),
        // Where Windows keeps its shell is the machine's own.
        (r#"[A-Za-z]:[^'" ]*cmd\.exe"#, "cmd.exe"),
    ] {
        out = sb_js::Regex::new(pattern, "i")
            .unwrap()
            .replace(&out, zero)
            .unwrap();
    }
    parse(&out).unwrap()
}

fn shell(places: &Places, input: &Value) -> Outcome {
    let here = places.unmask(input);
    let arguments: Object = get(&here, "input").unwrap().as_object().unwrap().clone();
    let context = ToolContext {
        project_path: places.root.clone(),
        working_directory: places.root.clone(),
        source_project_path: get_str(&here, "sourceProjectPath"),
        ..ToolContext::default()
    };
    let result = sb_rt::run(async move {
        ShellExecTool::new()
            .execute(arguments, context)
            .await
            .unwrap()
    })
    .unwrap();
    Outcome::ok(timeless(&masked(places, &common::result_value(result))))
}

#[test]
fn recorded_cases_replay() {
    let (_temp, places) = project();
    let file =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-tools/W10-WIN2/cases.json");
    let run = |case: &Case| match case.op.as_str() {
        "call" => {
            let scenario = case.input.clone();
            Outcome::ok(sb_rt::run(async move { call(scenario).await }).unwrap())
        }
        "line" => line(&places, &case.input),
        "shell" => shell(&places, &case.input),
        other => panic!("no op {other}"),
    };
    assert_replay(&file, run);
}
