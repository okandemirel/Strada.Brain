//! A real project, home and working directory for the tests that load a configuration, where
//! the originals mock `node:fs`.

#![allow(dead_code)]

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;

use sb_config::config::config::{ConfigCache, ConfigError, Host};
use sb_config::config::config_types::Config;
use sb_log::runtime_paths::{Env, Platform};
use sb_replay::TempDir;

pub const KEY: &str = "sk-test-key-123";

pub struct Project {
    _dir: TempDir,
    pub root: String,
    pub warnings: Rc<RefCell<Vec<String>>>,
}

impl Project {
    pub fn new() -> Self {
        let dir = TempDir::new().unwrap();
        // The temp folder of macOS is a link; a real path is what the loader reports.
        let root = fs::canonicalize(dir.path()).unwrap();
        let root = root.to_str().unwrap().to_owned();
        for folder in ["project", "home", "work"] {
            fs::create_dir_all(format!("{root}/{folder}")).unwrap();
        }
        Self {
            _dir: dir,
            root,
            warnings: Rc::default(),
        }
    }

    pub fn path(&self, name: &str) -> String {
        format!("{}/{name}", self.root)
    }

    pub fn host(&self, env: Env) -> Host {
        let sink = Rc::clone(&self.warnings);
        Host {
            env,
            cwd: self.path("work"),
            home_dir: self.path("home"),
            platform: Platform::Posix,
            time_zone: Some("UTC".to_owned()),
            warnings: Rc::new(move |line| sink.borrow_mut().push(line.to_owned())),
        }
    }

    pub fn said(&self) -> String {
        self.warnings.borrow().join("\n")
    }

    /// An environment of these variables alone.
    pub fn only(pairs: &[(&str, &str)]) -> Env {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    /// The least a configuration needs, and these on top.
    pub fn env(&self, pairs: &[(&str, &str)]) -> Env {
        let mut env = Env::from([
            ("ANTHROPIC_API_KEY".to_owned(), KEY.to_owned()),
            ("UNITY_PROJECT_PATH".to_owned(), self.path("project")),
        ]);
        env.extend(Self::only(pairs));
        env
    }

    pub fn load_env(&self, env: &Env) -> Result<Rc<Config>, ConfigError> {
        ConfigCache::default().load(Some(env), || self.host(Env::new()))
    }

    pub fn load(&self, pairs: &[(&str, &str)]) -> Rc<Config> {
        self.load_env(&self.env(pairs)).unwrap()
    }

    pub fn refusal(&self, pairs: &[(&str, &str)]) -> String {
        self.load_env(&self.env(pairs)).unwrap_err().to_string()
    }

    /// The least configuration with these variables, less one of them.
    pub fn without(&self, name: &str, pairs: &[(&str, &str)]) -> Env {
        let mut env = self.env(pairs);
        env.remove(name);
        env
    }
}
