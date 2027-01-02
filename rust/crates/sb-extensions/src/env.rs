//! `process.env` as the skills read and write it: one shared, ordered map that the env injector
//! changes, the gates read and every child process inherits.

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::trim;
use sb_log::runtime_paths::{self, same_name};
use sb_proc::host::{Child, Host, Listener, ProcError, SpawnSpec, SystemHost};

use crate::skills::skill_gating::OBJECT_MEMBERS;

#[derive(Default)]
pub struct ProcessEnv {
    /// `None` reads and writes what every part of this program reads: the laid environment of
    /// `sb_log::runtime_paths`. `Some` is an environment of its own.
    vars: Option<RefCell<Vec<(String, String)>>>,
}

/// What C reads of a string: up to a NUL.
fn c_string(text: &str) -> &str {
    text.split('\0').next().unwrap_or_default()
}

/// `String(process.env[key])` of a member of `Object.prototype`.
fn inherited(key: &str) -> Option<String> {
    match key {
        "__proto__" => Some("[object Object]".to_owned()),
        "constructor" => Some("function () { [native code] }".to_owned()),
        _ if OBJECT_MEMBERS.contains(&key) => Some(format!("function {key}() {{ [native code] }}")),
        _ => None,
    }
}

impl ProcessEnv {
    /// `process.env` of this program.
    pub fn process() -> Rc<Self> {
        Rc::new(ProcessEnv { vars: None })
    }

    pub fn from_entries(entries: Vec<(String, String)>) -> Rc<Self> {
        Rc::new(ProcessEnv {
            vars: Some(RefCell::new(entries)),
        })
    }

    /// `process.env[key]`, as text: a variable, else what every object inherits.
    pub fn get(&self, key: &str) -> Option<String> {
        let name = c_string(key);
        match &self.vars {
            Some(vars) => vars
                .borrow()
                .iter()
                .find(|(k, _)| same_name(k, name))
                .map(|(_, v)| v.clone()),
            None => runtime_paths::env_var(name),
        }
        .or_else(|| inherited(key))
    }

    /// `process.env[key] = value`: `setenv`, which reads up to a NUL and leaves out a name it
    /// does not take.
    pub fn set(&self, key: &str, value: &str) {
        let (key, value) = (c_string(key), c_string(value));
        if key.is_empty() || key.contains('=') {
            return;
        }
        let Some(vars) = &self.vars else {
            runtime_paths::set_env_var(key, value);
            return;
        };
        let mut vars = vars.borrow_mut();
        match vars.iter_mut().find(|(k, _)| same_name(k, key)) {
            Some((_, old)) => value.clone_into(old),
            None => vars.push((key.to_owned(), value.to_owned())),
        }
    }

    pub fn remove(&self, key: &str) {
        let key = c_string(key);
        match &self.vars {
            Some(vars) => vars.borrow_mut().retain(|(k, _)| !same_name(k, key)),
            None => runtime_paths::remove_env_var(key),
        }
    }

    pub fn entries(&self) -> Vec<(String, String)> {
        match &self.vars {
            Some(vars) => vars.borrow().clone(),
            None => runtime_paths::env_vars()
                .into_iter()
                .map(|(k, v)| {
                    (
                        k.to_string_lossy().into_owned(),
                        v.to_string_lossy().into_owned(),
                    )
                })
                .collect(),
        }
    }
}

/// The machine, with `process.env` being a [`ProcessEnv`].
pub struct EnvHost {
    pub env: Rc<ProcessEnv>,
    pub inner: Rc<dyn Host>,
}

impl EnvHost {
    /// `process.execPath` is the Node that `STRADA_NODE_PATH` names when this is made.
    pub fn system(env: Rc<ProcessEnv>) -> Rc<Self> {
        let inner = match env.get("STRADA_NODE_PATH").filter(|n| !trim(n).is_empty()) {
            Some(node) => SystemHost::with_exec_path(node),
            None => SystemHost::default(),
        };
        Rc::new(EnvHost {
            env,
            inner: Rc::new(inner),
        })
    }
}

impl Host for EnvHost {
    fn platform(&self) -> String {
        self.inner.platform()
    }
    fn env(&self) -> Vec<(String, String)> {
        self.env.entries()
    }
    fn exec_path(&self) -> String {
        self.inner.exec_path()
    }
    fn exists(&self, path: &str) -> bool {
        self.inner.exists(path)
    }
    fn now(&self) -> f64 {
        self.inner.now()
    }
    fn spawn(&self, spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        self.inner.spawn(spec, listener)
    }
    fn kill(&self, pid: f64, signal: &str) -> bool {
        self.inner.kill(pid, signal)
    }
}
