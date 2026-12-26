//! The recorded machine of `fixtures/sb-tools/W6-TOOL2/check/played-world.ts`: calls of the
//! shell, dotnet and git tools in order, each process answered by the next entry of the case.

// Test code may unwrap, and not every test file uses every helper.
#![allow(clippy::unwrap_used, dead_code)]

use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs;
use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::{IToolBase, ToolContext};
use sb_js::json::{Object, Value};
use sb_js::path;
use sb_proc::host::{Child, ChildEvent, ExitStatus, Host, Listener, ProcError, SpawnSpec};
use sb_tools::agents::tools::dotnet_tools::{DotnetBuildTool, DotnetTestTool, reset_failed_builds};
use sb_tools::agents::tools::shell_exec::ShellExecTool;

use super::w6t2_git_support::git_tool;
use super::w6t2_shell_support::{
    NOW, World, get, get_str, input, object, result_value, text, tree, walk,
};

/// A machine on which nothing starts.
struct Played {
    env: Vec<(String, String)>,
    here: Rc<World>,
    queue: RefCell<VecDeque<Value>>,
    spawned: RefCell<Vec<Value>>,
}

struct Pretended;

impl Child for Pretended {
    fn pid(&self) -> Option<i32> {
        None
    }
    fn kill(&self, _signal: &str) -> bool {
        false
    }
}

fn items(value: &Value, name: &str) -> Vec<Value> {
    match get(value, name) {
        Some(Value::Array(all)) => all.to_vec(),
        _ => Vec::new(),
    }
}

fn from_hex(hex: &str) -> Vec<u8> {
    let digit = |b: u8| char::from(b).to_digit(16).unwrap() as u8;
    hex.as_bytes()
        .chunks(2)
        .map(|pair| digit(pair[0]) << 4 | digit(pair[1]))
        .collect()
}

fn failure(error: &Value) -> ProcError {
    ProcError::System {
        message: get_str(error, "message").unwrap(),
        code: get_str(error, "code").unwrap(),
    }
}

/// `World::build`, and files whose bytes are no text.
fn build(world: &World, root: &str, entries: &[Value]) {
    for entry in entries {
        if let Some(hex) = get_str(entry, "hex") {
            let at = path::join(&[root, &get_str(entry, "path").unwrap()]);
            fs::create_dir_all(path::dirname(&at)).unwrap();
            fs::write(at, from_hex(&hex)).unwrap();
        } else {
            world.build(root, std::slice::from_ref(entry));
        }
    }
}

impl Host for Played {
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
        std::path::Path::new(path).exists()
    }
    fn now(&self) -> f64 {
        NOW
    }
    fn kill(&self, _pid: f64, _signal: &str) -> bool {
        false
    }

    fn spawn(&self, spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        let empty = Value::Object(Object::new());
        let answer = self.queue.borrow_mut().pop_front().unwrap_or(empty);
        let mut env = spec.env.unwrap();
        env.sort_by(|(a, _), (b, _)| sb_js::cmp16(a, b));
        self.spawned.borrow_mut().push(object(vec![
            ("command", text(&spec.file)),
            ("args", Value::Array(spec.args.iter().map(text).collect())),
            ("cwd", text(spec.cwd.unwrap())),
            (
                "env",
                Value::Object(env.iter().map(|(k, v)| (k.as_str(), text(v))).collect()),
            ),
        ]));
        if let Some(error) = get(&answer, "throws") {
            return Err(failure(error));
        }
        let reports = spec.args.iter().position(|a| a == "--results-directory");
        if let Some(at) = reports {
            build(&self.here, &spec.args[at + 1], &items(&answer, "reports"));
        }
        let mut stdout: Vec<Vec<u8>> = items(&answer, "chunks")
            .iter()
            .map(|hex| from_hex(&hex.as_str().unwrap().to_string_lossy()))
            .collect();
        let said = |name| self.here.here(&get_str(&answer, name).unwrap_or_default());
        stdout.push(said("out").into_bytes());
        let stderr = said("err").into_bytes();
        let signal = get_str(&answer, "signal");
        let status = ExitStatus {
            code: match (&signal, get(&answer, "code")) {
                (Some(_), _) => None,
                (None, Some(Value::Number(code))) => Some(*code as i32),
                _ => Some(0),
            },
            signal,
        };
        let error = get(&answer, "error").map(failure);
        sb_rt::detach("played process", async move {
            sb_rt::set_immediate().await;
            if let Some(error) = error {
                listener(ChildEvent::Error(error));
                return Ok(());
            }
            for chunk in stdout {
                listener(ChildEvent::Stdout(chunk));
            }
            listener(ChildEvent::Stderr(stderr));
            listener(ChildEvent::StdoutEnd);
            listener(ChildEvent::StderrEnd);
            listener(ChildEvent::Exit(status.clone()));
            listener(ChildEvent::Close(status));
            Ok(())
        });
        Ok(Rc::new(Pretended))
    }
}

pub async fn play(scenario: Value) -> Value {
    reset_failed_builds();
    let world = Rc::new(World::new());
    let here = |s: &str| world.here(s);
    let mut env = vec![
        ("PATH".to_owned(), "/nowhere".to_owned()),
        ("HOME".to_owned(), here("$B/home")),
        ("TMPDIR".to_owned(), here("$B/tmp")),
    ];
    if let Some(Value::Object(more)) = get(&scenario, "env") {
        for (key, value) in more.iter() {
            let (key, value) = (
                key.to_string(),
                here(&value.as_str().unwrap().to_string_lossy()),
            );
            env.retain(|(held, _)| *held != key);
            env.push((key, value));
        }
    }
    let host = Rc::new(Played {
        env,
        here: world.clone(),
        queue: RefCell::default(),
        spawned: RefCell::default(),
    });
    build(&world, &world.root, &items(&scenario, "files"));
    let empty = Value::Object(Object::new());
    let mut results = Vec::new();
    for step in items(&scenario, "steps") {
        *host.queue.borrow_mut() = items(&step, "played").into();
        let given = walk(get(&step, "context").unwrap_or(&empty), &here);
        let project = get_str(&given, "project").unwrap_or_else(|| world.root.clone());
        let controller = sb_rt::AbortController::new();
        controller.abort(sb_rt::AbortReason::Aborted);
        let context = ToolContext {
            project_path: project.clone(),
            working_directory: project,
            read_only: get(&given, "readOnly").is_some(),
            source_project_path: get_str(&given, "source"),
            signal: get(&given, "aborted").map(|_| controller.signal().clone()),
            ..ToolContext::default()
        };
        let arguments = input(&walk(get(&step, "input").unwrap(), &here));
        let on = host.clone();
        let answer = match get_str(&step, "tool").unwrap().as_str() {
            "shell_exec" => {
                ShellExecTool::with_host(on)
                    .execute(arguments, context)
                    .await
            }
            "dotnet_build" => {
                DotnetBuildTool::with_host(on)
                    .execute(arguments, context)
                    .await
            }
            "dotnet_test" => {
                DotnetTestTool::with_host(on)
                    .execute(arguments, context)
                    .await
            }
            git => git_tool(git, on).execute(arguments, context).await,
        };
        results.push(match answer {
            Ok(result) => result_value(result),
            Err(error) => object(vec![(
                "thrown",
                object(vec![
                    ("name", text(&error.name)),
                    ("message", text(&error.message)),
                    ("code", error.code.as_ref().map_or(Value::Null, text)),
                ]),
            )]),
        });
        let left = host.queue.borrow().len();
        results.push(object(vec![("left", Value::Number(left as f64))]));
    }
    let (mut files, mut tmp) = (Vec::new(), Vec::new());
    tree(&world.root, "", &mut files);
    tree(&path::join(&[&world.base, "tmp"]), "", &mut tmp);
    let out = object(vec![
        ("results", Value::Array(results)),
        ("spawned", Value::Array(host.spawned.borrow().clone())),
        ("tree", Value::Array(files)),
        ("tmp", Value::Array(tmp)),
    ]);
    walk(&out, &|s| world.mask(s))
}
