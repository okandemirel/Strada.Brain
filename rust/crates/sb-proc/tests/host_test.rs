//! What Node's `spawn` does with `options.env` before the system sees it, which no POSIX
//! recording reaches (`lib/child_process.js`, `normalizeSpawnArguments`).

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_proc::host::{
    Child, ChildEnv, Host, Listener, ProcError, SpawnOptions, SpawnSpec, Stdio, spawn,
};

struct Seen {
    platform: &'static str,
    env: Vec<(String, String)>,
    spec: RefCell<Option<SpawnSpec>>,
}

impl Host for Seen {
    fn platform(&self) -> String {
        self.platform.to_owned()
    }
    fn env(&self) -> Vec<(String, String)> {
        self.env.clone()
    }
    fn exec_path(&self) -> String {
        String::new()
    }
    fn exists(&self, _: &str) -> bool {
        false
    }
    fn now(&self) -> f64 {
        0.0
    }
    fn spawn(&self, spec: SpawnSpec, _: Listener) -> Result<Rc<dyn Child>, ProcError> {
        *self.spec.borrow_mut() = Some(spec);
        Err(ProcError::Thrown("not spawned".to_owned()))
    }
    fn kill(&self, _: f64, _: &str) -> bool {
        false
    }
}

fn env_seen(
    platform: &'static str,
    host_env: &[(&str, &str)],
    env: &[(&str, &str)],
) -> Vec<String> {
    let owned = |list: &[(&str, &str)]| {
        list.iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect::<Vec<_>>()
    };
    let host = Seen {
        platform,
        env: owned(host_env),
        spec: RefCell::default(),
    };
    let options = SpawnOptions {
        cwd: None,
        env: ChildEnv::Object(owned(env).into_iter().map(|(k, v)| (k, Some(v))).collect()),
        detached: false,
        windows_hide: false,
        stdio: Stdio::Output,
    };
    assert!(spawn(&host, "x", &[], options, Rc::new(|_| {})).is_err());
    let spec = host.spec.take().unwrap();
    spec.env
        .unwrap()
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect()
}

#[test]
fn on_windows_one_name_of_each_case_stays_the_first_in_sorted_order() {
    let env = [("path", "b"), ("PATH", "a"), ("Z", "z"), ("2", "n")];
    assert_eq!(env_seen("win32", &[], &env), ["2=n", "PATH=a", "Z=z"]);
    assert_eq!(
        env_seen("linux", &[], &env),
        ["2=n", "path=b", "PATH=a", "Z=z"]
    );
}

#[test]
fn the_coverage_folder_propagates_unless_the_environment_names_one() {
    let host = [("NODE_V8_COVERAGE", "/c")];
    assert_eq!(
        env_seen("linux", &host, &[("A", "1")]),
        ["A=1", "NODE_V8_COVERAGE=/c"]
    );
    assert_eq!(
        env_seen("linux", &host, &[("NODE_V8_COVERAGE", "")]),
        ["NODE_V8_COVERAGE="]
    );
}
