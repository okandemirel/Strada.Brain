//! What the W10-BOOT1 tests of the boot modules share: a logger of its own for each test, and
//! reading back what it was told.

#![allow(dead_code, clippy::unwrap_used, clippy::disallowed_methods)]

use std::sync::{Mutex, PoisonError};

use sb_config::config::config::{load_config, reset_config_cache};
use sb_config::config::config_types::Config;
use sb_config::config::config_types::types::providers::EmbeddingProvider;
use sb_js::json::Value;
use sb_log::Level;
use sb_log::logger::{Logger, LoggerConfig};
use sb_log::runtime_paths::Env;
use sb_replay::TempDir;

/// The original's mock logger: a real one that writes to a file of its own.
pub struct Log {
    pub logger: &'static Logger,
    _folder: TempDir,
}

impl Log {
    pub fn new() -> Self {
        let folder = TempDir::new().unwrap();
        let mut config = LoggerConfig::new("debug", format!("{}/log.txt", folder.path()).into());
        config.console = Box::new(std::io::sink());
        let logger = Box::leak(Box::new(Logger::new(config).unwrap()));
        Self {
            logger,
            _folder: folder,
        }
    }

    /// The members of every line logged at `level` with exactly `message`.
    pub fn lines(&self, level: Level, message: &str) -> Vec<Value> {
        self.logger
            .ring_buffer()
            .into_iter()
            .filter(|e| e.level == level && e.message.to_string_lossy() == message)
            .map(|e| Value::Object(e.meta.unwrap_or_default()))
            .collect()
    }

    pub fn messages(&self, level: Level) -> Vec<String> {
        self.logger
            .ring_buffer()
            .into_iter()
            .filter(|e| e.level == level)
            .map(|e| e.message.to_string_lossy())
            .collect()
    }
}

pub fn strings(values: &[&str]) -> Value {
    Value::Array(values.iter().map(|v| Value::from(*v)).collect())
}

/// A configuration loaded from an environment of `home` alone, then stripped of every provider
/// and channel credential: what the original's `makeConfig()` starts from. Nothing of the
/// process's environment reaches it.
pub fn base_config(home: &str) -> Config {
    static LOADING: Mutex<()> = Mutex::new(());
    let _loading = LOADING.lock().unwrap_or_else(PoisonError::into_inner);
    std::fs::create_dir_all(format!("{home}/project/Assets")).unwrap();
    let env: Env = [
        ("HOME", home.to_owned()),
        ("STRADA_HOME", format!("{home}/.strada")),
        ("UNITY_PROJECT_PATH", format!("{home}/project")),
        ("GEMINI_API_KEY", "placeholder".to_owned()),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value))
    .collect();
    reset_config_cache();
    let mut config = (*load_config(Some(&env)).unwrap()).clone();
    reset_config_cache();
    config.anthropic_api_key = None;
    config.anthropic_auth_token = None;
    config.openai_api_key = None;
    config.gemini_api_key = None;
    config.deepseek_api_key = None;
    config.kimi_api_key = None;
    config.provider_chain = None;
    config.provider_models = None;
    config.provider_base_urls = None;
    config.ollama_base_url = None;
    config.memory.db_path = format!("{home}/memory");
    config.memory.enabled = false;
    config.rag.enabled = false;
    config.rag.provider = EmbeddingProvider::Auto;
    config.telegram.bot_token = None;
    config.discord.bot_token = None;
    config.slack.bot_token = None;
    config.teams.app_id = None;
    config.teams.app_password = None;
    config
}

/// The folder's path with its links resolved.
pub fn resolved(folder: &TempDir) -> String {
    let path = sb_log::node_fs::canonicalize(folder.path()).unwrap();
    path.to_str().unwrap().to_owned()
}
