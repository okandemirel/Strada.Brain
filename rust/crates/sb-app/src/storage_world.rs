//! What the commands that open the databases reach: the environment (`.env` laid over the
//! process environment) and the home of its user.

use std::rc::Rc;

use sb_config::config::config_types::Config;
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_log::runtime_paths::{self, Env, Platform};
use sb_sqlite::Db;

use crate::command_io::Thrown;

pub struct StorageWorld<'a> {
    pub env: &'a Env,
    /// `os.homedir()`.
    pub home: &'a str,
}

impl StorageWorld<'_> {
    /// `loadConfigSafe()`.
    pub fn load_config(&self) -> Result<Rc<Config>, String> {
        sb_config::config::config::load_config(Some(self.env)).map_err(|e| e.to_string())
    }

    /// `join(config.memory.dbPath, "learning.db")`.
    pub fn learning_db(config: &Config) -> String {
        sb_js::path::join(&[&config.memory.db_path, "learning.db"])
    }

    /// The Strada home whose maintenance lock the databases look for.
    pub fn strada_home(&self) -> String {
        let cwd = runtime_paths::resolve_launch_cwd(self.env, self.home);
        runtime_paths::resolve_strada_home(self.env, self.home, &cwd, Platform::current())
    }

    /// `new LearningStorage(dbPath)`, not yet initialized.
    pub fn learning_storage(&self, config: &Config) -> Result<LearningStorage, Thrown> {
        let db = Db::spawn().map_err(|e| e.to_string())?;
        Ok(LearningStorage::with_strada_home(
            db,
            Self::learning_db(config),
            self.strada_home(),
        ))
    }
}
