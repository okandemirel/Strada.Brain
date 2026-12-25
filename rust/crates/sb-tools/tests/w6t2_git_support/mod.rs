//! The recorded git world of `fixtures/sb-tools/W6-TOOL2/git-report/git-world.ts`: a project
//! folder, a host whose `git` logs how it was started and prints canned text, and one call of
//! one tool.

// Test code may unwrap, and not every test file uses every helper.
#![allow(clippy::unwrap_used, clippy::unimplemented, dead_code)]

use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_proc::host::{Child, ChildEvent, ExitStatus, Host, Listener, ProcError, SpawnSpec};
use sb_tools::agents::tools::git_tools::*;

pub fn text(s: impl AsRef<str>) -> Value {
    Value::String(JsString::from(s.as_ref()))
}

pub fn object(properties: Vec<(&str, Value)>) -> Value {
    let mut object = Object::new();
    for (key, value) in properties {
        if !matches!(value, Value::Undefined) {
            object.insert(key, value);
        }
    }
    Value::Object(object)
}

pub fn get<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    value.as_object().and_then(|o| o.get(name))
}

pub fn get_str(value: &Value, name: &str) -> Option<String> {
    match get(value, name) {
        Some(Value::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    }
}

pub fn string_of(value: &Value) -> String {
    match value {
        Value::String(s) => s.to_string_lossy(),
        other => panic!("not a string: {other:?}"),
    }
}

pub fn get_bool(value: &Value, name: &str) -> bool {
    matches!(get(value, name), Some(Value::Bool(true)))
}

pub fn items(value: Option<&Value>) -> Vec<Value> {
    match value {
        Some(Value::Array(items)) => items.to_vec(),
        _ => Vec::new(),
    }
}

/// `value` with every `from` in its strings replaced.
pub fn replaced(value: &Value, from: &str, to: &str) -> Value {
    match value {
        Value::String(s) => {
            let from: Vec<u16> = from.encode_utf16().collect();
            let units = s.units();
            let mut out = Vec::new();
            let mut at = 0;
            while at < units.len() {
                if !from.is_empty() && units[at..].starts_with(&from) {
                    out.extend(to.encode_utf16());
                    at += from.len();
                } else {
                    out.push(units[at]);
                    at += 1;
                }
            }
            Value::String(JsString::from_units(out))
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|v| replaced(v, from, to))
                .collect::<Vec<_>>(),
        ),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), replaced(v, from, to)))
                .collect(),
        ),
        other => other.clone(),
    }
}

struct Rule {
    argv: Vec<String>,
    stdout: String,
    stderr: String,
    code: i32,
    always: bool,
    used: bool,
}

fn rules(value: Option<&Value>) -> Vec<Rule> {
    items(value)
        .iter()
        .map(|rule| Rule {
            argv: items(get(rule, "argv"))
                .iter()
                .map(|part| string_of(part))
                .collect(),
            stdout: get_str(rule, "stdout").unwrap_or_default(),
            stderr: get_str(rule, "stderr").unwrap_or_default(),
            code: match get(rule, "code") {
                Some(Value::Number(n)) => *n as i32,
                _ => 0,
            },
            always: get_bool(rule, "always"),
            used: false,
        })
        .collect()
}

struct Started;

impl Child for Started {
    fn pid(&self) -> Option<i32> {
        Some(4242)
    }
    fn kill(&self, _signal: &str) -> bool {
        false
    }
}

pub struct FakeGit {
    env: Vec<(String, String)>,
    rules: RefCell<Vec<Rule>>,
    calls: RefCell<Vec<Value>>,
    missing: bool,
}

impl FakeGit {
    pub fn new(env: Vec<(String, String)>, script: Option<&Value>, missing: bool) -> Rc<Self> {
        Rc::new(FakeGit {
            env,
            rules: RefCell::new(rules(script)),
            calls: RefCell::default(),
            missing,
        })
    }

    pub fn calls(&self) -> Vec<Value> {
        self.calls.borrow().clone()
    }
}

impl Host for FakeGit {
    fn platform(&self) -> String {
        "linux".to_owned()
    }
    fn env(&self) -> Vec<(String, String)> {
        self.env.clone()
    }
    fn exec_path(&self) -> String {
        "/w6/node".to_owned()
    }
    fn exists(&self, path: &str) -> bool {
        Path::new(path).exists()
    }
    fn now(&self) -> f64 {
        0.0
    }
    fn kill(&self, _pid: f64, _signal: &str) -> bool {
        false
    }

    fn spawn(&self, spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        assert_eq!(spec.file, "git");
        let cwd = spec.cwd.unwrap();
        if self.missing || !Path::new(&cwd).exists() {
            drop(sb_rt::start(async move {
                sb_rt::set_immediate().await;
                listener(ChildEvent::Error(ProcError::System {
                    message: "spawn git ENOENT".to_owned(),
                    code: "ENOENT".to_owned(),
                }));
            }));
            return Ok(Rc::new(Started));
        }
        let mut env: Vec<(String, String)> = spec.env.unwrap();
        env.retain(|(key, _)| key != "PATH");
        env.sort();
        self.calls.borrow_mut().push(object(vec![
            (
                "argv",
                Value::Array(spec.args.iter().map(text).collect::<Vec<_>>()),
            ),
            ("cwd", text(&cwd)),
            (
                "env",
                Value::Object(
                    env.iter()
                        .map(|(k, v)| (k.as_str(), text(v)))
                        .collect::<Object>(),
                ),
            ),
        ]));
        let (mut stdout, mut stderr, mut code) = (String::new(), String::new(), 0);
        if let Some(rule) = self.rules.borrow_mut().iter_mut().find(|rule| {
            (rule.always || !rule.used)
                && spec.args.len() >= rule.argv.len()
                && rule.argv.iter().zip(&spec.args).all(|(a, b)| a == b)
        }) {
            rule.used = true;
            stdout.clone_from(&rule.stdout);
            stderr.clone_from(&rule.stderr);
            code = rule.code;
        }
        drop(sb_rt::start(async move {
            sb_rt::set_immediate().await;
            if !stdout.is_empty() {
                listener(ChildEvent::Stdout(stdout.into_bytes()));
            }
            if !stderr.is_empty() {
                listener(ChildEvent::Stderr(stderr.into_bytes()));
            }
            listener(ChildEvent::StdoutEnd);
            listener(ChildEvent::StderrEnd);
            let status = ExitStatus {
                code: Some(code),
                signal: None,
            };
            listener(ChildEvent::Exit(status.clone()));
            listener(ChildEvent::Close(status));
        }));
        Ok(Rc::new(Started))
    }
}

pub fn git_tool(name: &str, host: Rc<dyn Host>) -> Box<dyn ITool> {
    match name {
        "git_status" => Box::new(GitStatusTool::with_host(host)),
        "git_diff" => Box::new(GitDiffTool::with_host(host)),
        "git_log" => Box::new(GitLogTool::with_host(host)),
        "git_commit" => Box::new(GitCommitTool::with_host(host)),
        "git_branch_list" => Box::new(GitBranchListTool::with_host(host)),
        "git_branch" => Box::new(GitBranchTool::with_host(host)),
        "git_push" => Box::new(GitPushTool::with_host(host)),
        "git_stash" => Box::new(GitStashTool::with_host(host)),
        other => panic!("no tool {other}"),
    }
}

pub fn encode_result(result: &ToolExecutionResult) -> Value {
    object(vec![
        ("content", Value::String(result.content.clone())),
        (
            "isError",
            result.is_error.map_or(Value::Undefined, Value::Bool),
        ),
    ])
}

fn tree(root: &Path, under: &str, out: &mut Vec<Value>) {
    let Ok(entries) = fs::read_dir(root.join(under)) else {
        return;
    };
    let mut names: Vec<String> = entries
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort_by(|a, b| sb_js::cmp16(a, b));
    for name in names {
        let rel = if under.is_empty() {
            name
        } else {
            format!("{under}/{name}")
        };
        if fs::symlink_metadata(root.join(&rel)).unwrap().is_dir() {
            out.push(Value::Array(vec![text(&rel), text("dir")]));
            tree(root, &rel, out);
        } else {
            let body = fs::read_to_string(root.join(&rel)).unwrap();
            out.push(Value::Array(vec![text(&rel), text(body)]));
        }
    }
}

/// Runs one recorded git case.
pub async fn run_git_scenario(scenario: Value) -> Value {
    let base = sb_replay::TempDir::new().unwrap();
    let base_path = std::path::PathBuf::from(base.path());
    let root_path = base_path.join("project");
    fs::create_dir(&root_path).unwrap();
    let root = root_path.to_str().unwrap().to_owned();
    for file in items(get(&scenario, "files")) {
        let at = root_path.join(get_str(&file, "path").unwrap());
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(at, get_str(&file, "text").unwrap().replace("$T", &root)).unwrap();
    }
    let mut env: Vec<(String, String)> = get(&scenario, "env")
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .map(|(k, v)| (k.to_string_lossy(), string_of(v)))
                .collect()
        })
        .unwrap_or_default();
    env.push(("PATH".to_owned(), "/w6/bin".to_owned()));
    let script = get(&scenario, "rules").map(|rules| replaced(rules, "$T", &root));
    let host = FakeGit::new(env, script.as_ref(), get_bool(&scenario, "noGit"));

    let project = if get_bool(&scenario, "noProject") {
        format!("{root}/gone")
    } else {
        root.clone()
    };
    let context = scenario_context(&scenario, &project);
    let tool = git_tool(&get_str(&scenario, "tool").unwrap(), host.clone());
    let input = replaced(get(&scenario, "input").unwrap(), "$T", &root);
    let outcome = match tool
        .execute(input.as_object().unwrap().clone(), context)
        .await
    {
        Ok(result) => ("result", encode_result(&result)),
        Err(error) => (
            "threw",
            object(vec![
                ("name", text(&error.name)),
                ("message", text(&error.message)),
            ]),
        ),
    };
    let mut files = Vec::new();
    tree(&root_path, "", &mut files);
    let answer = object(vec![
        outcome,
        ("calls", Value::Array(host.calls())),
        ("tree", Value::Array(files)),
    ]);
    replaced(&answer, &root, "$T")
}

fn scenario_context(scenario: &Value, project: &str) -> ToolContext {
    let given = get(scenario, "context");
    let controller = sb_rt::AbortController::new();
    if given.is_some_and(|c| get_bool(c, "aborted")) {
        controller.abort(sb_rt::AbortReason::Aborted);
    }
    ToolContext {
        project_path: project.to_owned(),
        working_directory: project.to_owned(),
        read_only: given.is_some_and(|c| get_bool(c, "readOnly")),
        signal: Some(controller.signal().clone()),
        ..ToolContext::default()
    }
}
