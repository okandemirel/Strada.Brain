//! A real repository for the tests of `git-tools.test.ts`: git is the machine's own.

#![allow(clippy::unwrap_used, dead_code)]

use std::fs;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_js::json::{Object, Value, parse};
use sb_proc::host::{Child, Host, Listener, ProcError, SpawnSpec, SystemHost};
use sb_replay::TempDir;

/// Keeps this machine's git settings out of every git child of these tests.
pub const ISOLATION: [(&str, &str); 2] = [
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
];

/// The machine's host, whose git children see none of the machine's git settings.
pub fn isolated() -> Rc<dyn Host> {
    WithVariable::host("STRADA_TEST_ISOLATED", "1")
}

/// Runs git for the fixture's own writes. `GIT_DIR` and friends (set when this runs under a
/// git hook) would aim them at the real repository, so no `GIT_*` name crosses.
pub fn git_in(cwd: &str, args: &[&str]) -> String {
    let mut command = Command::new("git");
    command.args(args).current_dir(cwd);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    command.envs(ISOLATION);
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

pub fn write(root: &str, relative: &str, body: &str) {
    let at = Path::new(root).join(relative);
    fs::create_dir_all(at.parent().unwrap()).unwrap();
    fs::write(at, body).unwrap();
}

pub fn read(root: &str, relative: &str) -> String {
    fs::read_to_string(Path::new(root).join(relative)).unwrap()
}

/// A repository with `file.txt` committed.
pub struct Repo {
    /// Removed with the repository.
    _dir: TempDir,
    pub root: String,
}

impl Repo {
    pub fn new() -> Repo {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        for args in [
            &["init"][..],
            &["config", "user.email", "test@test.com"],
            &["config", "user.name", "Test"],
            &["config", "commit.gpgsign", "false"],
            &["config", "core.autocrlf", "false"],
        ] {
            git_in(&root, args);
        }
        write(&root, "file.txt", "hello\n");
        git_in(&root, &["add", "."]);
        git_in(&root, &["commit", "-m", "initial"]);
        Repo { _dir: dir, root }
    }

    pub fn git(&self, args: &[&str]) -> String {
        git_in(&self.root, args)
    }

    pub fn write(&self, relative: &str, body: &str) {
        write(&self.root, relative, body);
    }
}

pub fn context(root: &str) -> ToolContext {
    ToolContext {
        project_path: root.to_owned(),
        working_directory: root.to_owned(),
        ..ToolContext::default()
    }
}

pub fn read_only(root: &str) -> ToolContext {
    ToolContext {
        read_only: true,
        ..context(root)
    }
}

pub fn input(json: &str) -> Object {
    match parse(json).unwrap() {
        Value::Object(ref object) => object.clone(),
        other => panic!("not an object: {other:?}"),
    }
}

/// `tool.execute(input, context)`.
pub async fn execute(tool: &dyn IToolBase, json: &str, context: ToolContext) -> Answer {
    Answer::from(tool.execute(input(json), context).await.unwrap())
}

#[derive(Clone, Debug)]
pub struct Answer {
    pub content: String,
    pub is_error: Option<bool>,
}

impl From<ToolExecutionResult> for Answer {
    fn from(result: ToolExecutionResult) -> Self {
        Answer {
            content: result.content.to_string_lossy(),
            is_error: result.is_error,
        }
    }
}

impl Answer {
    pub fn failed(&self) -> bool {
        self.is_error == Some(true)
    }
}

/// The machine's host with one more variable in the environment of this process.
pub struct WithVariable(pub SystemHost, pub String, pub String);

impl WithVariable {
    pub fn host(name: &str, value: &str) -> Rc<dyn Host> {
        Rc::new(WithVariable(
            SystemHost::default(),
            name.to_owned(),
            value.to_owned(),
        ))
    }
}

impl Host for WithVariable {
    fn platform(&self) -> String {
        self.0.platform()
    }
    fn env(&self) -> Vec<(String, String)> {
        let mut env = self.0.env();
        env.push((self.1.clone(), self.2.clone()));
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
    fn spawn(&self, mut spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        // Added here: the tools pass only a few names on from `env()`.
        let mut env = spec.env.take().unwrap_or_else(|| self.env());
        env.extend(ISOLATION.map(|(name, value)| (name.to_owned(), value.to_owned())));
        spec.env = Some(env);
        self.0.spawn(spec, listener)
    }
    fn kill(&self, pid: f64, signal: &str) -> bool {
        self.0.kill(pid, signal)
    }
}
