//! Child processes on Windows as the original starts, hears and ends them: each case is run by
//! the TypeScript under `node` and by this port on the same machine, and the answers compared.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]
#![cfg(windows)]

use std::cell::RefCell;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::rc::Rc;

use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_proc::daemon::deployment::bounded_process::{
    BoundedProcessOptions, run_bounded_process_with,
};
use sb_proc::host::{
    Child, ErrorCode, ExecFileOptions, Host, Listener, ProcError, SpawnSpec, SystemHost,
    exec_file_shell, std_command,
};
use sb_proc::utils::execFileNoThrow::exec_file_no_throw;
use sb_proc::utils::process_runner::{RunOptions, run_process, run_process_with};
use sb_replay::TempDir;

#[derive(Clone, Default)]
struct Case {
    op: &'static str,
    file: String,
    args: Vec<String>,
    cwd: String,
    timeout: f64,
    path: Option<String>,
    comspec: Option<String>,
    number: i32,
}

impl Case {
    fn json(&self) -> Value {
        let mut out = Object::new();
        out.insert("op", self.op);
        out.insert("file", self.file.as_str());
        let args = self.args.iter().map(|a| Value::from(a.as_str())).collect();
        out.insert("args", Value::Array(args));
        out.insert("cwd", self.cwd.as_str());
        out.insert("timeout", Value::Number(self.timeout));
        for (name, value) in [("path", &self.path), ("comspec", &self.comspec)] {
            if let Some(value) = value {
                out.insert(name, value.as_str());
            }
        }
        out.insert("number", Value::Number(f64::from(self.number)));
        Value::Object(out)
    }
}

/// This machine, with another `comspec`.
struct WithComspec(SystemHost, Option<String>);

impl Host for WithComspec {
    fn platform(&self) -> String {
        self.0.platform()
    }
    fn env(&self) -> Vec<(String, String)> {
        let mut env = self.0.env();
        if let Some(comspec) = &self.1 {
            env.retain(|(name, _)| !name.eq_ignore_ascii_case("comspec"));
            env.push(("ComSpec".to_owned(), comspec.clone()));
        }
        env
    }
    fn exec_path(&self) -> String {
        self.0.exec_path()
    }
    fn exists(&self, path: &str) -> bool {
        self.0.exists(path)
    }
    fn now(&self) -> f64 {
        self.0.now()
    }
    fn spawn(&self, spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        self.0.spawn(spec, listener)
    }
    fn kill(&self, pid: f64, signal: &str) -> bool {
        self.0.kill(pid, signal)
    }
}

fn threw(error: &ProcError) -> Value {
    Value::Array(vec![
        "threw".into(),
        error.name().into(),
        error.code().map_or(Value::Null, Value::from),
        error.to_string().into(),
    ])
}

fn text(text: &JsString) -> Value {
    Value::String(text.clone())
}

/// `process.env` with another `PATH`, which is a name of its own beside `Path` there.
fn with_path(path: &str) -> Vec<(String, Option<String>)> {
    let mut env = SystemHost::default().env();
    env.retain(|(name, _)| name != "PATH");
    env.push(("PATH".to_owned(), path.to_owned()));
    env.into_iter().map(|(k, v)| (k, Some(v))).collect()
}

async fn ours(case: &Case, node: &str) -> Value {
    match case.op {
        "run" => {
            let ran = run_process(RunOptions {
                command: case.file.clone(),
                args: case.args.clone(),
                cwd: case.cwd.clone(),
                timeout_ms: case.timeout,
                env: case.path.as_deref().map(with_path),
                max_output: None,
                signal: None,
            });
            match ran.await {
                Ok(r) => Value::Array(vec![
                    Value::Number(r.exit_code as f64),
                    r.stdout.into(),
                    r.stderr.into(),
                    r.timed_out.into(),
                ]),
                Err(error) => threw(&error),
            }
        }
        "noThrow" => {
            let extra = case
                .path
                .clone()
                .map(|path| vec![("PATH".to_owned(), path)]);
            let ran = exec_file_no_throw(
                &case.file,
                &case.args,
                Some(case.timeout),
                extra.as_deref(),
                Some(&case.cwd),
            );
            match ran.await {
                Ok(r) => Value::Array(vec![
                    Value::Number(r.exit_code as f64),
                    text(&r.stdout),
                    text(&r.stderr),
                    r.timed_out.map_or(Value::Null, Value::from),
                ]),
                Err(error) => threw(&error),
            }
        }
        "bounded" => {
            let host = Rc::new(SystemHost::with_exec_path(node.to_owned()));
            let options = BoundedProcessOptions {
                command: case.file.clone(),
                args: Some(case.args.clone()),
                cwd: case.cwd.clone(),
                timeout_ms: case.timeout,
                env: case.path.as_deref().map(with_path),
                max_output_chars: 1e6,
                kill_tree_on_exit: false,
                on_spawn: None,
            };
            let r = run_bounded_process_with(host, options).await.unwrap();
            Value::Array(vec![
                r.exit_code.map_or(Value::Null, |c| Value::Number(c as f64)),
                r.signal.map_or(Value::Null, Value::from),
                text(&r.stdout),
                text(&r.stderr),
                r.timed_out.into(),
                r.error.map_or(Value::Null, |e| e.to_string().into()),
            ])
        }
        "sync" => {
            let path = case.path.as_deref();
            let ran = std_command(&case.file, Some(&case.cwd), path).and_then(|mut command| {
                let command = command.args(&case.args).current_dir(&case.cwd);
                command
                    .env("PATH", path.unwrap())
                    .stdin(Stdio::null())
                    .output()
            });
            match ran {
                Ok(out) => Value::Array(vec![
                    Value::Number(f64::from(out.status.code().unwrap() as u32)),
                    String::from_utf8(out.stdout).unwrap().into(),
                    String::from_utf8(out.stderr).unwrap().into(),
                    Value::Null,
                ]),
                Err(error) => Value::Array(vec![
                    Value::Null,
                    Value::Null,
                    Value::Null,
                    sb_log::node_fs::code(&error).into(),
                ]),
            }
        }
        "shell" => {
            let done = sb_rt::Task::pending();
            let settle = done.clone();
            exec_file_shell(
                &WithComspec(SystemHost::default(), case.comspec.clone()),
                &case.file,
                &case.args,
                ExecFileOptions {
                    cwd: Some(case.cwd.clone()),
                    timeout: case.timeout,
                    ..ExecFileOptions::default()
                },
                move |error, stdout, stderr| {
                    let killed = error.as_ref().is_some_and(|e| e.killed).into();
                    let code = match error.as_ref().map(|e| &e.code) {
                        Some(ErrorCode::Exit(code)) => Value::Number(*code as f64),
                        Some(ErrorCode::Name(name)) => name.as_str().into(),
                        Some(ErrorCode::Null) | None => Value::Null,
                    };
                    settle.settle(Value::Array(vec![
                        error.map_or(Value::Null, |e| e.message.into()),
                        code,
                        killed,
                        text(&stdout),
                        text(&stderr),
                    ]));
                },
            )
            .unwrap();
            done.await
        }
        "signal" => {
            let mut child = Command::new(node)
                .args(["-e", "setTimeout(() => {}, 60000)"])
                .stdin(Stdio::null())
                .spawn()
                .unwrap();
            let pid = i32::try_from(child.id()).unwrap();
            let said = sb_log::node_process::kill(pid, case.number);
            let _ = child.kill();
            child.wait().unwrap();
            said.err().unwrap_or("ok").into()
        }
        other => panic!("{other}"),
    }
}

/// What the original says of the cases, and the path of its `node`.
fn original(cases: &[Case]) -> (Vec<Value>, String) {
    let driver =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-proc/windows-live.mjs");
    let which = Command::new("node")
        .args(["-p", "process.execPath"])
        .output()
        .unwrap();
    let node = String::from_utf8(which.stdout).unwrap().trim().to_owned();
    let mut child = Command::new(&node)
        .args(["--no-warnings"])
        .arg(driver)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let given = Value::Array(cases.iter().map(Case::json).collect());
    let mut stdin = child.stdin.take().unwrap();
    let given = json::stringify(&given).unwrap().to_string();
    stdin.write_all(given.as_bytes()).unwrap();
    drop(stdin);
    let said = child.wait_with_output().unwrap();
    assert!(
        said.status.success(),
        "{}",
        String::from_utf8_lossy(&said.stderr)
    );
    let said = json::parse(&String::from_utf8(said.stdout).unwrap()).unwrap();
    (said.as_array().unwrap().to_vec(), node)
}

fn compare(cases: Vec<Case>) {
    let (theirs, node) = original(&cases);
    assert_eq!(theirs.len(), cases.len());
    let count = cases.len();
    let wrong = sb_rt::run(async move {
        let mut wrong = Vec::new();
        for (case, theirs) in cases.iter().zip(theirs) {
            let show = |value: &Value| json::stringify(value).unwrap().to_string();
            let ours = ours(case, &node).await;
            if show(&ours) != show(&theirs) {
                wrong.push(format!(
                    "{}\n  node {}\n  port {}",
                    show(&case.json()),
                    show(&theirs),
                    show(&ours)
                ));
            }
        }
        wrong
    })
    .unwrap();
    assert!(
        wrong.is_empty(),
        "{} of {count} differ:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// The three ways the original starts a program without a shell.
fn each_way(case: &Case) -> impl Iterator<Item = Case> {
    let case = case.clone();
    ["run", "noThrow", "bounded"]
        .into_iter()
        .map(move |op| Case { op, ..case.clone() })
}

fn case(file: &str, args: &[&str], cwd: &str) -> Case {
    Case {
        file: file.to_owned(),
        args: args.iter().map(|&a| a.to_owned()).collect(),
        cwd: cwd.to_owned(),
        timeout: 60_000.0,
        ..Case::default()
    }
}

/// A folder of programs: copies of `cmd.exe`, and files that are none.
fn programs() -> (TempDir, String) {
    let dir = TempDir::new().unwrap();
    let root = dir.path().to_owned();
    let root = root.replace('/', "\\");
    let system = std::env::var("SystemRoot").unwrap();
    for name in ["bin", "bin\\in ner", "a;b", "here.exe"] {
        std::fs::create_dir_all(format!("{root}\\{name}")).unwrap();
    }
    for name in [
        "local.exe",
        "bin\\both.com",
        "bin\\tool.v2.exe",
        "bin\\in ner\\deep.exe",
        "a;b\\semi.exe",
        "bin\\noext",
        "bin\\dot..exe",
    ] {
        std::fs::copy(
            format!("{system}\\System32\\cmd.exe"),
            format!("{root}\\{name}"),
        )
        .unwrap();
    }
    std::fs::write(format!("{root}\\bin\\both.exe"), "no program").unwrap();
    std::fs::write(format!("{root}\\bin\\text.exe"), "no program").unwrap();
    std::fs::write(
        format!("{root}\\say.cmd"),
        "@echo off\r\necho [%~1] [%~2]\r\necho wrong 1>&2\r\nexit /b 5\r\n",
    )
    .unwrap();
    (dir, root)
}

#[test]
fn exit_codes() {
    let here = std::env::temp_dir().to_string_lossy().into_owned();
    let mut cases = Vec::new();
    for code in [
        "0",
        "1",
        "255",
        "256",
        "259",
        "-1",
        "-1073741819",
        "3221225477",
        "2147483647",
        "2147483648",
    ] {
        let script = format!("process.stderr.write('e'); process.exit({code})");
        cases.extend(each_way(&case("node", &["-e", &script], &here)));
    }
    cases.extend(each_way(&case("cmd", &["/d", "/c", "exit -5"], &here)));
    compare(cases);
}

#[test]
fn arguments_and_output() {
    let here = std::env::temp_dir().to_string_lossy().into_owned();
    let script = "process.stdout.write(JSON.stringify([process.argv0, ...process.argv.slice(1)]))";
    let mut cases = Vec::new();
    for args in [
        vec!["", "", " "],
        vec!["\\", "\\\\", "\\\"", "\"\"", "\" \""],
        vec![
            "a\\\\ b\\\\",
            "c:\\pro gram\\",
            "x\\\"y z\\\\\"",
            "--k=\"v w\"",
        ],
        vec![
            "new\nline",
            "\t",
            "'q q'",
            "*",
            "?.js",
            "a^b",
            "%SystemRoot%",
            "!x!",
        ],
        vec!["ı İ ß", "\u{a0}", "\u{2003}wide", "日本\"語", "🎮\\"],
    ] {
        let mut all = vec!["-e", script, "--"];
        all.extend(args);
        cases.extend(each_way(&case("node", &all, &here)));
    }
    compare(cases);
}

#[test]
fn the_look_up_of_a_program() {
    let (_dir, root) = programs();
    let exit = ["/d", "/c", "exit 7"];
    let bin = format!("{root}\\bin");
    let mut cases = Vec::new();
    let mut add = |file: &str, path: Option<String>| {
        cases.extend(each_way(&Case {
            path,
            ..case(file, &exit, &root)
        }));
    };
    for file in [
        "no-such",
        "no-such.exe",
        ".\\no-such",
        "sub/no-such",
        "Q:\\no-such",
        "C:no-such",
        ".",
        "..",
        "bin",
        "here",
        "here.exe",
        "local",
        "LOCAL.EXE",
        ".\\local",
        "./local",
        "bin/both",
        "bin\\text",
        "bin\\text.exe",
        "bin\\noext",
        "bin\\tool.v2",
        "bin/in ner/deep",
        "bin\\dot.",
        "say",
        "say.cmd",
        "say.CMD ",
        "say.cmd..",
        "say.cmd\t. .",
        "say.cmd\u{a0}",
        "say.bat",
        ".cmd",
        "x.cmd.exe",
        "say.cmd\\",
        "nul",
        " ",
        "",
    ] {
        add(file, None);
    }
    add(&format!("{root}\\local"), None);
    add(&format!("\\\\?\\{root}\\local.exe"), None);
    add(&format!("{}local", root.get(..2).unwrap()), None);
    add(&format!("{}\\local", root.get(2..).unwrap()), None);
    for (file, path) in [
        ("both", bin.clone()),
        ("tool.v2", format!("{bin}\\")),
        ("tool.v2.exe", format!(";;{bin};")),
        ("deep", "C:\\none;bin/in ner".to_owned()),
        ("deep", format!("\"{bin}\\in ner\"")),
        ("semi", format!("\"{root}\\a;b\"")),
        ("semi", format!("'{root}\\a;b';{bin}")),
        ("semi", format!("{root}\\a;b")),
        ("both", format!("\"{bin}")),
        ("text", bin.clone()),
        ("noext", bin.clone()),
        ("local", String::new()),
        ("both", String::new()),
    ] {
        add(file, Some(path));
    }
    compare(cases);
}

/// `std::process::Command` started through `std_command`: a program that the system's folder
/// has too is that of the `PATH`, and one that only the working directory has is found there.
#[test]
fn the_look_up_for_a_synchronous_start() {
    let (_dir, root) = programs();
    let bin = format!("{root}\\bin");
    let system = format!("{}\\System32", std::env::var("SystemRoot").unwrap());
    // `std` looks in `System32` for this one before any `PATH` it was not given.
    for name in ["sort.exe", "where.exe"] {
        std::fs::copy(format!("{system}\\cmd.exe"), format!("{bin}\\{name}")).unwrap();
    }
    let mut cases = Vec::new();
    for (file, path) in [
        ("sort", format!("{bin};{system}")),
        ("where", format!("{bin};{system}")),
        ("sort.exe", format!("{bin};{system}")),
        ("local", system.clone()),
        ("local", String::new()),
        ("both", bin.clone()),
        ("both", format!("{system};{bin}")),
        ("tool.v2", bin.clone()),
        ("text", bin.clone()),
        // Not on the `PATH`, whatever `std` would find beside it.
        ("cmd", bin.clone()),
        ("no-such", bin.clone()),
        ("bin\\both", String::new()),
        ("deep", format!("\"{bin}\\in ner\"")),
    ] {
        cases.push(Case {
            op: "sync",
            path: Some(path),
            ..case(file, &["/d", "/c", "exit 7"], &root)
        });
    }
    compare(cases);
}

#[test]
fn folders_that_are_none() {
    let (_dir, root) = programs();
    let mut cases = Vec::new();
    for cwd in ["gone", "say.cmd", "bin", "gone\\deeper"] {
        let cwd = format!("{root}\\{cwd}");
        cases.extend(each_way(&case("cmd", &["/d", "/c", "exit 7"], &cwd)));
        cases.extend(each_way(&case("no-such", &[], &cwd)));
    }
    compare(cases);
}

#[test]
fn a_shell() {
    let (_dir, root) = programs();
    let shell = |file: &str, args: &[&str], comspec: Option<&str>| Case {
        op: "shell",
        comspec: comspec.map(str::to_owned),
        ..case(file, args, &root)
    };
    let mut cases = vec![
        shell("say.cmd", &["one", "two words"], None),
        shell("say", &["\"two words\"", "%OS%"], None),
        shell("say.cmd", &["a&exit", "9"], None),
        shell("no-such.cmd", &["x"], None),
        shell("exit", &["-1073741819"], None),
        shell("echo", &["\"quoted\"", "^&", "é"], None),
        shell("echo hi", &[], None),
        shell("echo", &["x"], Some("")),
        shell("echo", &["x"], Some("cmd")),
        shell("echo", &["x"], Some("CMD.EXE")),
        shell("echo", &["x"], Some("no-such-shell")),
        // Any other shell gets `-c` and the line as one argument.
        shell("no-such-file.js", &["\"x y\""], Some("node")),
    ];
    let system = std::env::var("SystemRoot").unwrap();
    cases.push(shell(
        "echo",
        &["x"],
        Some(&format!("{system}\\System32\\cmd")),
    ));
    compare(cases);
}

#[test]
fn a_timeout() {
    let here = std::env::temp_dir().to_string_lossy().into_owned();
    // `ping` outlives the `cmd` it was started by unless the whole tree is ended.
    let tree = Case {
        timeout: 1_500.0,
        ..case(
            "cmd",
            &["/d", "/c", "echo first& ping -n 30 127.0.0.1 >nul"],
            &here,
        )
    };
    let mut cases: Vec<Case> = each_way(&tree).collect();
    cases.push(Case {
        op: "shell",
        file: "echo first& ping -n 30 127.0.0.1 >nul".to_owned(),
        args: Vec::new(),
        ..tree
    });
    compare(cases);
}

/// This machine under an environment of the test's, writing down what is started.
struct Told {
    host: SystemHost,
    env: Vec<(String, String)>,
    started: Rc<RefCell<Vec<String>>>,
}

impl Host for Told {
    fn platform(&self) -> String {
        self.host.platform()
    }
    fn env(&self) -> Vec<(String, String)> {
        self.env.clone()
    }
    fn exec_path(&self) -> String {
        self.host.exec_path()
    }
    fn exists(&self, path: &str) -> bool {
        self.host.exists(path)
    }
    fn now(&self) -> f64 {
        self.host.now()
    }
    fn spawn(&self, spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        self.started.borrow_mut().push(spec.file.clone());
        self.host.spawn(spec, listener)
    }
    fn kill(&self, pid: f64, signal: &str) -> bool {
        self.host.kill(pid, signal)
    }
}

/// `process.env` finds a name in any case: which `taskkill` a timeout starts.
#[test]
fn the_taskkill_of_this_machine() {
    let system = std::env::var("SystemRoot").unwrap();
    let cases: Vec<Case> = ["SystemRoot", "SYSTEMROOT", "systemRoot", "WINDIR", "other"]
        .into_iter()
        .map(|name| Case {
            op: "taskkill",
            args: vec![name.to_owned(), system.to_lowercase()],
            ..Case::default()
        })
        .collect();
    let (theirs, _) = original(&cases);
    for (case, theirs) in cases.iter().zip(theirs) {
        let mut env = SystemHost::default().env();
        env.retain(|(name, _)| {
            !name.eq_ignore_ascii_case("SystemRoot") && !name.eq_ignore_ascii_case("windir")
        });
        env.push((case.args[0].clone(), case.args[1].clone()));
        let started = Rc::<RefCell<Vec<String>>>::default();
        let host = Rc::new(Told {
            host: SystemHost::default(),
            env,
            started: started.clone(),
        });
        let options = RunOptions {
            command: "ping".to_owned(),
            args: vec!["-n".to_owned(), "30".to_owned(), "127.0.0.1".to_owned()],
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
            timeout_ms: 300.0,
            env: None,
            max_output: None,
            signal: None,
        };
        let ran = sb_rt::run(async move { run_process_with(host, options).await });
        assert!(ran.unwrap().unwrap().timed_out);
        let theirs = theirs.as_str().unwrap().to_string_lossy();
        assert_eq!(started.borrow().get(1), Some(&theirs), "{}", case.args[0]);
    }
}

#[test]
fn every_signal() {
    compare(
        (-1..=40)
            .map(|number| Case {
                op: "signal",
                number,
                ..Case::default()
            })
            .collect(),
    );
}

#[test]
fn npm_runs_beside_its_node() {
    let here = std::env::temp_dir().to_string_lossy().into_owned();
    let cases = ["npm", "NPM.cmd", "npx"].map(|file| Case {
        op: "bounded",
        ..case(file, &["--version"], &here)
    });
    compare(cases.to_vec());
}
