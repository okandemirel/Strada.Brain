//! One world and its host, and the calls the counterparts of the original's tests make on it.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_js::json::{Value, parse};
use sb_proc::host::{Child, ChildEvent, ExitStatus, Host, Listener, ProcError, SpawnSpec};

use super::{TestHost, World, input, tool};

pub fn json(text: &str) -> Value {
    parse(text).unwrap()
}

/// `JSON.stringify(text)`.
pub fn quoted(text: &str) -> String {
    sb_js::json::stringify(&super::text(text)).unwrap()
}

pub struct Session {
    pub world: World,
    pub host: Rc<TestHost>,
}

impl Session {
    pub fn new() -> Self {
        Self::with_env(&[])
    }

    pub fn with_env(more: &[(&str, &str)]) -> Self {
        let world = World::new();
        let more: Vec<(String, String)> = more
            .iter()
            .map(|(k, v)| ((*k).to_owned(), world.here(v)))
            .collect();
        #[cfg_attr(unix, allow(unused_mut))]
        let mut env = world.env(&more);
        // The Unix tools these command lines call, as Git for Windows brings them.
        #[cfg(windows)]
        if let Some(tools) = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .filter(|dir| dir.join("git.exe").is_file())
            .find_map(|dir| Some(dir.parent()?.join("usr").join("bin")).filter(|d| d.is_dir()))
        {
            if let Some((_, path)) = env.iter_mut().find(|(k, _)| k == "PATH") {
                *path = format!("{path};{}", tools.display());
            }
        }
        let host = TestHost::new(env);
        Session { world, host }
    }

    pub fn context(&self) -> ToolContext {
        ToolContext {
            project_path: self.world.root.clone(),
            working_directory: self.world.root.clone(),
            ..ToolContext::default()
        }
    }

    pub async fn call(
        &self,
        name: &str,
        arguments: &str,
        context: ToolContext,
    ) -> ToolExecutionResult {
        tool(name, self.host.clone())
            .execute(input(&json(arguments)), context)
            .await
            .unwrap()
    }

    pub async fn shell(&self, arguments: &str) -> ToolExecutionResult {
        self.call("shell_exec", arguments, self.context()).await
    }

    /// `shell_exec` of one command.
    pub async fn line(&self, command: &str) -> ToolExecutionResult {
        self.shell(&format!(r#"{{"command":{}}}"#, quoted(command)))
            .await
    }

    pub async fn build(&self, arguments: &str) -> ToolExecutionResult {
        self.call("dotnet_build", arguments, self.context()).await
    }

    pub async fn test(&self, arguments: &str) -> ToolExecutionResult {
        self.call("dotnet_test", arguments, self.context()).await
    }
}

pub fn content(result: &ToolExecutionResult) -> String {
    result.content.to_string_lossy()
}

pub fn is_error(result: &ToolExecutionResult) -> bool {
    result.is_error == Some(true)
}

pub fn meta(result: &ToolExecutionResult, name: &str) -> Option<Value> {
    result
        .metadata
        .as_ref()
        .and_then(|m| m.extra.get(name).cloned())
}

/// What one scripted process does.
#[derive(Default)]
pub struct Done {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i64,
    /// It prints, and goes on until it is killed.
    pub hangs: bool,
}

type Script = dyn Fn(&SpawnSpec) -> Done;

/// A machine whose processes are played by the test.
pub struct ScriptHost {
    pub env: Vec<(String, String)>,
    pub specs: RefCell<Vec<SpawnSpec>>,
    pub script: RefCell<Rc<Script>>,
}

impl ScriptHost {
    pub fn new(
        env: Vec<(String, String)>,
        script: impl Fn(&SpawnSpec) -> Done + 'static,
    ) -> Rc<Self> {
        Rc::new(ScriptHost {
            env,
            specs: RefCell::default(),
            script: RefCell::new(Rc::new(script)),
        })
    }
}

struct ScriptChild(Listener, bool);

fn ended(listener: &Listener, code: i64) {
    let status = ExitStatus {
        code: Some(code),
        signal: None,
    };
    listener(ChildEvent::StdoutEnd);
    listener(ChildEvent::StderrEnd);
    listener(ChildEvent::Exit(status.clone()));
    listener(ChildEvent::Close(status));
}

impl Child for ScriptChild {
    fn pid(&self) -> Option<i32> {
        Some(1)
    }
    fn kill(&self, _signal: &str) -> bool {
        if self.1 {
            ended(&self.0, 143);
        }
        true
    }
}

impl Host for ScriptHost {
    fn platform(&self) -> String {
        "linux".to_owned()
    }
    fn env(&self) -> Vec<(String, String)> {
        self.env.clone()
    }
    fn exec_path(&self) -> String {
        "/usr/bin/node".to_owned()
    }
    fn exists(&self, path: &str) -> bool {
        std::path::Path::new(path).exists()
    }
    fn now(&self) -> f64 {
        super::NOW
    }
    fn spawn(&self, spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        let script = self.script.borrow().clone();
        let done = script(&spec);
        self.specs.borrow_mut().push(spec);
        let hangs = done.hangs;
        let heard = listener.clone();
        sb_rt::detach("scripted process", async move {
            sb_rt::next_tick().await;
            if !done.stdout.is_empty() {
                heard(ChildEvent::Stdout(done.stdout.into_bytes()));
            }
            if !done.stderr.is_empty() {
                heard(ChildEvent::Stderr(done.stderr.into_bytes()));
            }
            if !done.hangs {
                ended(&heard, done.exit_code);
            }
            Ok(())
        });
        Ok(Rc::new(ScriptChild(listener, hangs)))
    }
    fn kill(&self, _pid: f64, _signal: &str) -> bool {
        false
    }
}
