//! `process.env` as the skills read and write it: one shared, ordered map that the env injector
//! changes, the gates read and every child process inherits.

use std::cell::RefCell;
use std::rc::Rc;

use sb_proc::host::{Child, Host, Listener, ProcError, SpawnSpec, SystemHost};

#[derive(Default)]
pub struct ProcessEnv {
    vars: RefCell<Vec<(String, String)>>,
}

impl ProcessEnv {
    /// A copy of this process's environment.
    pub fn from_process() -> Rc<Self> {
        let vars = std::env::vars_os()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.to_string_lossy().into_owned(),
                )
            })
            .collect();
        Rc::new(ProcessEnv {
            vars: RefCell::new(vars),
        })
    }

    pub fn from_entries(entries: Vec<(String, String)>) -> Rc<Self> {
        Rc::new(ProcessEnv {
            vars: RefCell::new(entries),
        })
    }

    pub fn get(&self, key: &str) -> Option<String> {
        self.vars
            .borrow()
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    }

    pub fn set(&self, key: &str, value: &str) {
        let mut vars = self.vars.borrow_mut();
        match vars.iter_mut().find(|(k, _)| k == key) {
            Some((_, old)) => value.clone_into(old),
            None => vars.push((key.to_owned(), value.to_owned())),
        }
    }

    pub fn remove(&self, key: &str) {
        self.vars.borrow_mut().retain(|(k, _)| k != key);
    }

    pub fn entries(&self) -> Vec<(String, String)> {
        self.vars.borrow().clone()
    }
}

/// The machine, with `process.env` being a [`ProcessEnv`].
pub struct EnvHost {
    pub env: Rc<ProcessEnv>,
    pub inner: Rc<dyn Host>,
}

impl EnvHost {
    pub fn system(env: Rc<ProcessEnv>) -> Rc<Self> {
        Rc::new(EnvHost {
            env,
            inner: Rc::new(SystemHost::default()),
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
