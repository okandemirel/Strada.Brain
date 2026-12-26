//! The checker's own cases, recorded from the original by the scripts of
//! `fixtures/sb-tools/W6-TOOL2/check/`, and the draws of the other recorders with other seeds.

// Test code may unwrap. The answers of a case-telling disk, so Linux only.
#![allow(clippy::unwrap_used)]
#![cfg(target_os = "linux")]

mod w6t2_check_support;
mod w6t2_git_support;
mod w6t2_report_support;
mod w6t2_shell_support;
mod w6t2_vault_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use sb_contracts::agents::tools::tool_core_interface::{IToolBase, ToolContext};
use sb_js::json::Value;
use sb_js::{JsError, path};
use sb_replay::{Case, Outcome, assert_replay};
use sb_tools::agents::tools::shell_exec::{
    SensitiveScanOptions, ShellExecTool, predicate_exit_codes, sensitive_command_paths,
};
use w6t2_shell_support::{TestHost, get, get_str, object, result_value, text, walk};

fn thrown(name: &str, message: &str) -> Value {
    object(vec![(
        "thrown",
        object(vec![("name", text(name)), ("message", text(message))]),
    )])
}

/// The folder the lines are judged in, as `record-lines.ts` builds it.
struct Folder {
    base: String,
    root: String,
}

static NEXT: AtomicU32 = AtomicU32::new(0);

impl Folder {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "w6t2-check-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&base).unwrap();
        let base = fs::canonicalize(&base).unwrap().display().to_string();
        let root = path::join(&[&base, "project"]);
        let link = |to: &str, name: &str| {
            std::os::unix::fs::symlink(to, path::join(&[&root, name])).unwrap();
        };
        for file in [
            ".env",
            "Keys/server.pem",
            "Keys/deploy.key",
            ".git/config",
            ".ssh/known",
            "sub/a.cs",
            "sub/b.json",
            "sub/deep/.env",
            "sub/deep/n.txt",
            "README.md",
            "a b",
            "é.pem",
            "😀.key",
            "e",
            "nv",
            "Xenv",
            "../home/.ssh/id_rsa",
        ] {
            let at = path::join(&[&root, file]);
            fs::create_dir_all(path::dirname(&at)).unwrap();
            fs::write(at, "x").unwrap();
        }
        link("sub", "linked");
        link(".", "loop");
        link("nowhere", "dangling");
        Folder { base, root }
    }

    fn here(&self, s: &str) -> String {
        s.replace("$T", &self.root).replace("$B", &self.base)
    }

    fn mask(&self, s: &str) -> String {
        s.replace(&self.root, "$T").replace(&self.base, "$B")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn judged(answer: Result<Vec<Value>, JsError>) -> Value {
    match answer {
        Ok(all) => Value::Array(all),
        Err(e) => thrown(&format!("{:?}", e.kind), &e.message),
    }
}

fn judge_line(folder: &Folder, input: &Value) -> Value {
    let given = walk(input, &|s| folder.here(s));
    let command = get_str(&given, "command").unwrap();
    let cwd = get_str(&given, "cwd").unwrap();
    let env: Vec<(String, String)> = match get(&given, "env") {
        Some(Value::Object(env)) => env
            .iter()
            .map(|(k, v)| (k.to_string(), v.as_str().unwrap().to_string_lossy()))
            .collect(),
        _ => Vec::new(),
    };
    let budget = match get(&given, "budget") {
        Some(Value::Number(n)) => Some(*n),
        _ => None,
    };
    let options = SensitiveScanOptions {
        env: env.clone(),
        home: get_str(&given, "home"),
        cmd: Some(matches!(get(&given, "cmd"), Some(Value::Bool(true)))),
        glob_entry_budget: budget,
    };
    let scan = judged(
        sensitive_command_paths(&command, &cwd, &options)
            .map(|hits| hits.iter().map(text).collect()),
    );
    let predicate = judged(
        predicate_exit_codes(&get_str(input, "command").unwrap()).map(|codes| {
            codes
                .into_iter()
                .map(|c| Value::Number(f64::from(c)))
                .collect()
        }),
    );
    // The scan is over text: a line with half a character reaches it through the tool.
    let whole = get(input, "command").unwrap().as_str().unwrap();
    let mut answer = Vec::new();
    if whole.to_utf8().is_some() {
        answer = vec![("scan", scan), ("predicate", predicate)];
    }
    // A refusal cuts the command at 200 units, and the folder's name is not as long elsewhere.
    let template = get(input, "command").unwrap().as_str().unwrap();
    let marks = template
        .units()
        .windows(2)
        .filter(|pair| pair[0] == 0x24 && (pair[1] == 0x54 || pair[1] == 0x42))
        .count();
    if budget.is_none() && (marks == 0 || template.len() + 100 * marks <= 200) {
        let mut process = vec![("PATH".to_owned(), format!("{}/nowhere", folder.base))];
        process.extend(env);
        let host = TestHost::new(process);
        let mut arguments = sb_js::json::Object::new();
        arguments.insert("command", get(&given, "command").unwrap().clone());
        let on = host.clone();
        let exec = sb_rt::run(async move {
            let controller = sb_rt::AbortController::new();
            controller.abort(sb_rt::AbortReason::Aborted);
            let context = ToolContext {
                project_path: cwd.clone(),
                working_directory: cwd,
                signal: Some(controller.signal().clone()),
                ..ToolContext::default()
            };
            match ShellExecTool::with_host(on)
                .execute(arguments, context)
                .await
            {
                Ok(result) => result_value(result),
                Err(e) => thrown(&e.name, &e.message),
            }
        })
        .unwrap();
        assert_eq!(host.spawns.get(), 0, "a generated command reached spawn");
        answer.push(("exec", exec));
    }
    walk(&object(answer), &|s| folder.mask(s))
}

fn replay(file: &Path) {
    let folder = Folder::new();
    let report = assert_replay(file, |case: &Case| {
        let input = case.input.clone();
        match case.op.as_str() {
            "line" => Outcome::ok(judge_line(&folder, &input)),
            "played" => Outcome::ok(sb_rt::run(w6t2_check_support::play(input)).unwrap()),
            "run" => Outcome::ok(sb_rt::run(w6t2_shell_support::run(input)).unwrap()),
            "git" => Outcome::ok(
                sb_rt::run(async move { w6t2_git_support::run_git_scenario(input).await }).unwrap(),
            ),
            "report" => {
                let before = w6t2_report_support::ring();
                let (results, calls) =
                    sb_rt::run(
                        async move { w6t2_report_support::run_report_scenario(input).await },
                    )
                    .unwrap();
                let after = w6t2_report_support::ring();
                let lines = after.get(before.len()..).unwrap_or_default().to_vec();
                Outcome::ok(object(vec![
                    ("results", Value::Array(results)),
                    ("calls", Value::Array(calls)),
                    ("logged", Value::Array(lines)),
                ]))
            }
            "limiter" => Outcome::ok(w6t2_report_support::run_limiter(&input)),
            "call" => Outcome::Ok(w6t2_vault_support::run(input)),
            other => panic!("no op {other}"),
        }
    });
    assert!(report.total > 0, "no cases in {}", file.display());
}

fn committed(name: &str) -> PathBuf {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-tools/W6-TOOL2/check"
    ))
    .join(name)
}

/// `SB_W6T2_CHECK` names another recording, drawn with another seed.
#[test]
fn lines_replay() {
    let other = std::env::var_os("SB_W6T2_CHECK").map(PathBuf::from);
    replay(&other.unwrap_or_else(|| committed("lines.json")));
}

#[test]
fn played_processes_replay() {
    replay(&committed("played.json"));
}

#[test]
fn vault_calls_replay() {
    replay(&committed("vaults.json"));
}
