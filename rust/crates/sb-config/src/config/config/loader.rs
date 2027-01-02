//! `loadConfig` and its cache.

use std::cell::RefCell;
use std::io::Write;
use std::rc::Rc;
use std::sync::OnceLock;

use sb_contracts::types::index::ValidationResult;
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::runtime_paths::{self, Env, Platform, RuntimePathOptions};

use super::assemble::validate_config_with;
use super::env_source::load_from_env;
use super::overlay;
use super::paths::{resolve_memory_db_path, validate_project_path};
use crate::config::config_types::Config;
use crate::config::retired_settings::find_retired_settings;
use crate::dotenv::{EncryptedVault, check_vault};
use crate::presets::get_preset;

/// What `config.ts` takes from its process.
#[derive(Clone)]
pub struct Host {
    /// `process.env`, the `.env` already laid under it.
    pub env: Env,
    pub cwd: String,
    pub home_dir: String,
    pub platform: Platform,
    /// `Intl.DateTimeFormat().resolvedOptions().timeZone`.
    pub time_zone: Option<String>,
    /// Takes each line `console.warn` would print.
    pub warnings: Rc<dyn Fn(&str)>,
}

impl Host {
    /// The logger does not exist yet when the configuration is read, so this is stderr.
    pub(super) fn warn(&self, message: &str) {
        (self.warnings)(&format!("[config] {message}"));
    }
}

/// What the configuration refuses to load with; each prints as the original's error does.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    #[error(
        "Invalid SYSTEM_PRESET \"{0}\". Valid values: free, budget, balanced, performance, premium"
    )]
    SystemPreset(String),
    #[error("Invalid configuration:\n{0}")]
    Invalid(String),
    #[error("{0}")]
    ProjectPath(String),
    /// The first 100 units of the variable, which can end inside a surrogate pair.
    #[error("DELEGATION_TYPES is not valid JSON: {}", .0.to_string_lossy())]
    DelegationTypesJson(JsString),
    #[error("DELEGATION_TYPES validation failed: {0}")]
    DelegationTypesInvalid(String),
    #[error("Invalid BIND_HOST {shown}: {reason}")]
    BindHost { shown: String, reason: String },
    #[error(transparent)]
    EncryptedVault(#[from] EncryptedVault),
}

impl ConfigError {
    /// The message as the original holds it, lone surrogates included.
    pub fn message(&self) -> JsString {
        match self {
            ConfigError::DelegationTypesJson(head) => {
                let mut units: Vec<u16> = "DELEGATION_TYPES is not valid JSON: "
                    .encode_utf16()
                    .collect();
                units.extend_from_slice(head.units());
                JsString::from_units(units)
            }
            other => JsString::from(other.to_string().as_str()),
        }
    }
}

/// `dotenv.config({ path: resolveDotenvPath() })`: the `.env` fills in what `env` does not
/// define. A file that cannot be read says nothing.
pub fn load_dotenv_overlay(
    env: &mut Env,
    module_dir: Option<String>,
) -> Result<(), EncryptedVault> {
    let path = runtime_paths::resolve_dotenv_path(&RuntimePathOptions {
        env: Some(env.clone()),
        module_dir,
        ..RuntimePathOptions::default()
    });
    check_vault(&path, env.get("DOTENV_KEY").map(String::as_str))?;
    let Ok(bytes) = std::fs::read(sb_log::node_fs::named(&path)) else {
        return Ok(());
    };
    let Ok(parsed) = crate::dotenv::parse(&String::from_utf8_lossy(&bytes)) else {
        return Ok(());
    };
    for (key, value) in parsed.iter() {
        let Some(value) = value.as_str() else {
            continue;
        };
        // `process.env` holds a value up to its first NUL.
        let mut value = value.to_string_lossy();
        if let Some(at) = value.find('\0') {
            value.truncate(at);
        }
        env.entry(key.to_string_lossy()).or_insert(value);
    }
    Ok(())
}

/// What the `.env` adds to this process, read the first time, as the module's import does.
/// Nothing when the program has laid its `.env` already: the original loads it once, and what it
/// says of `STRADA_HOME` or `DOTENV_KEY` finds no other file.
fn dotenv_file() -> &'static Result<Env, EncryptedVault> {
    static DOTENV: OnceLock<Result<Env, EncryptedVault>> = OnceLock::new();
    static LAID: OnceLock<Result<Env, EncryptedVault>> = OnceLock::new();
    if runtime_paths::loaded_env().is_some() {
        return LAID.get_or_init(|| Ok(Env::new()));
    }
    DOTENV.get_or_init(|| {
        let before = runtime_paths::process_env();
        let mut after = before.clone();
        load_dotenv_overlay(&mut after, None)?;
        after.retain(|key, _| !before.contains_key(key));
        Ok(after)
    })
}

/// The refusal the original's import would end the process with, asked before a configuration
/// is read.
pub(super) fn dotenv_check() -> Result<(), ConfigError> {
    dotenv_file()
        .as_ref()
        .map_or_else(|e| Err(e.clone().into()), |_| Ok(()))
}

/// This process's own host, the `.env` laid under it. Nothing of an encrypted one is there.
pub fn process_host() -> Host {
    static NONE: OnceLock<Env> = OnceLock::new();
    let file = dotenv_file()
        .as_ref()
        .unwrap_or_else(|_| NONE.get_or_init(Env::new));
    let mut env = runtime_paths::process_env();
    for (key, value) in file {
        env.entry(key.clone()).or_insert_with(|| value.clone());
    }
    // Node reads the home and the zone from the environment the `.env` was laid under.
    let home_dir = file
        .get("HOME")
        .cloned()
        .unwrap_or_else(runtime_paths::home_dir);
    let time_zone = match file.get("TZ") {
        Some(tz) => sb_js::date::host_zone(Some(tz)).id,
        None => sb_js::date::system_zone().0.map(str::to_owned),
    };
    Host {
        env,
        cwd: runtime_paths::safe_current_working_directory(&home_dir),
        home_dir,
        platform: Platform::current(),
        time_zone,
        warnings: Rc::new(|line| {
            // A closed stderr loses the warning, as it does in Node.
            let _ = writeln!(std::io::stderr(), "{line}");
        }),
    }
}

fn load(env_override: Option<&Env>, host: &Host) -> Result<Config, ConfigError> {
    let env = env_override.unwrap_or(&host.env);
    let mut raw = load_from_env(env, host);

    let memory = resolve_memory_db_path(
        env.get("MEMORY_DB_PATH").map(String::as_str),
        env,
        &host.cwd,
        host,
    );
    raw.insert("memoryDbPath", Value::from(memory.path.as_str()));
    if let Some(under_home) = &memory.legacy_kept {
        host.warn(&format!(
            "Using {} for this installation's databases, left from before STRADA_HOME was set; \
             move it to {under_home} to keep it with the rest of this installation's state, \
             or set MEMORY_DB_PATH to say which it should be.",
            memory.path
        ));
    }

    // The preset is resolved before validation: the credential gate must see the chain the run
    // will use.
    let preset_name = env.get("SYSTEM_PRESET").filter(|n| !n.is_empty());
    let preset = preset_name.and_then(|name| get_preset(name));
    if let (Some(name), None) = (preset_name, preset) {
        return Err(ConfigError::SystemPreset(name.clone()));
    }
    let chain_set = env.get("PROVIDER_CHAIN").is_some_and(|v| !v.is_empty());
    if let Some(preset) = preset
        && !chain_set
    {
        raw.insert("providerChain", Value::from(preset.provider_chain));
    }

    let mut config = match validate_config_with(&Value::Object(raw), host)? {
        ValidationResult::Valid { value } => value,
        ValidationResult::Invalid { errors } => {
            let lines: Vec<String> = errors
                .iter()
                .map(|e| format!("  - {}: {}", e.path, e.message))
                .collect();
            return Err(ConfigError::Invalid(lines.join("\n")));
        }
    };

    let real = validate_project_path(&config.unity_project_path, host)
        .map_err(ConfigError::ProjectPath)?;

    let models = overlay::provider_models(env, preset, &config);
    let urls = overlay::provider_base_urls(&config);
    config.unity_project_path = real;
    config.retired_settings = Some(find_retired_settings(env));
    config.provider_models = Some(models);
    config.provider_base_urls = (!urls.is_empty()).then_some(urls);
    if let Some(preset) = preset {
        overlay::apply_preset(&mut config, env, preset);
    }
    Ok(config)
}

/// The cached configuration of one owner thread.
#[derive(Default)]
pub struct ConfigCache {
    cached: RefCell<Option<Rc<Config>>>,
}

impl ConfigCache {
    /// Loads and validates. With an override the result is read from that map and not cached.
    pub fn load(
        &self,
        env_override: Option<&Env>,
        host: impl FnOnce() -> Host,
    ) -> Result<Rc<Config>, ConfigError> {
        if env_override.is_none()
            && let Some(cached) = self.get()
        {
            return Ok(cached);
        }
        let config = Rc::new(load(env_override, &host())?);
        if env_override.is_none() {
            *self.cached.borrow_mut() = Some(Rc::clone(&config));
        }
        Ok(config)
    }

    /// `loadConfig()` with no override, where `env` is the process environment: the cached
    /// configuration, or the one read from `env` and cached.
    pub fn load_process(
        &self,
        env: &Env,
        host: impl FnOnce() -> Host,
    ) -> Result<Rc<Config>, ConfigError> {
        if let Some(cached) = self.get() {
            return Ok(cached);
        }
        let config = Rc::new(load(Some(env), &host())?);
        *self.cached.borrow_mut() = Some(Rc::clone(&config));
        Ok(config)
    }

    pub fn reset(&self) {
        *self.cached.borrow_mut() = None;
    }

    pub fn get(&self) -> Option<Rc<Config>> {
        self.cached.borrow().clone()
    }
}

thread_local! {
    static CACHE: ConfigCache = ConfigCache::default();
}

/// `loadConfig(envOverride)`.
pub fn load_config(env_override: Option<&Env>) -> Result<Rc<Config>, ConfigError> {
    dotenv_check()?;
    CACHE.with(|cache| cache.load(env_override, process_host))
}

/// The original's `loadConfig()` with no override in a program that hands its environment
/// over as a map (`.env` laid over the process environment). What it returns is what
/// [`get_cached_config`] gives from then on.
pub fn load_process_config(env: &Env) -> Result<Rc<Config>, ConfigError> {
    dotenv_check()?;
    CACHE.with(|cache| cache.load_process(env, process_host))
}

/// `loadConfigSafe()`: the message instead of an error.
pub fn load_config_safe() -> Result<Rc<Config>, String> {
    load_config(None).map_err(|e| e.to_string())
}

/// `resetConfigCache()`.
pub fn reset_config_cache() {
    CACHE.with(ConfigCache::reset);
}

/// `getCachedConfig()`.
pub fn get_cached_config() -> Option<Rc<Config>> {
    CACHE.with(ConfigCache::get)
}
