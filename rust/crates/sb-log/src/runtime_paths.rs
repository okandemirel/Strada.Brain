//! `common/runtime-paths.ts`: where the install, its configuration and its home are.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::Path;
use std::sync::{LazyLock, Mutex, OnceLock, PoisonError};

use sb_js::json::{self, Value};
use sb_js::path;

use crate::node_fs;

/// A process environment, as text.
pub type Env = HashMap<String, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Win32,
    Posix,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(windows) {
            Platform::Win32
        } else {
            Platform::Posix
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimePaths {
    pub install_root: String,
    pub config_root: String,
    pub source_checkout: bool,
}

/// `RuntimePathOptions`; what is absent is read from the process. `module_dir` stands for the
/// folder of `moduleUrl`.
#[derive(Clone, Debug, Default)]
pub struct RuntimePathOptions {
    pub module_dir: Option<String>,
    pub cwd: Option<String>,
    pub env: Option<Env>,
    pub home_dir: Option<String>,
    pub platform: Option<Platform>,
    pub install_root: Option<String>,
    pub source_checkout: Option<bool>,
}

/// What was laid over the process environment, and what stood there before.
struct Laid {
    set: Env,
    before: HashMap<String, Option<OsString>>,
}

static LAID: OnceLock<Laid> = OnceLock::new();

/// From here on [`env_var_os`] answers as `process.env` does after `config.ts` has loaded the
/// `.env`: with the values of `env`, which the program built over its own environment. Only the
/// first call counts.
pub fn lay_env(env: &Env) {
    let mut set = Env::new();
    let mut before = HashMap::new();
    for (key, value) in env {
        let own = std::env::var_os(key);
        if own.as_ref().map(|v| v.to_string_lossy()).as_deref() != Some(value.as_str()) {
            set.insert(key.clone(), value.clone());
            before.insert(key.clone(), own);
        }
    }
    let _ = LAID.set(Laid { set, before });
}

/// `process.env[name]`, as the process holds it.
pub fn env_var_os(name: &str) -> Option<OsString> {
    match LAID.get().and_then(|laid| laid.set.get(name)) {
        Some(value) => Some(value.into()),
        None => std::env::var_os(name),
    }
}

/// [`env_var_os`] as text.
pub fn env_var(name: &str) -> Option<String> {
    env_var_os(name).map(|v| v.to_string_lossy().into_owned())
}

/// The value the program was started with, whatever the `.env` says: what Node itself reads
/// while it starts, and what a script that loads no `.env` sees.
pub fn startup_env_var_os(name: &str) -> Option<OsString> {
    match LAID.get().and_then(|laid| laid.before.get(name)) {
        Some(value) => value.clone(),
        None => std::env::var_os(name),
    }
}

/// `process.env`.
pub fn process_env() -> Env {
    let mut env: Env = std::env::vars_os()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .collect();
    if let Some(laid) = LAID.get() {
        env.extend(laid.set.clone());
    }
    env
}

/// `os.homedir()`: `HOME` when set, empty or not, else the account's.
pub fn home_dir() -> String {
    env_var_os("HOME")
        .map(Into::into)
        .or_else(std::env::home_dir)
        .map(|p: std::path::PathBuf| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn current_dir() -> Option<String> {
    std::env::current_dir()
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
}

/// `getSafeCurrentWorkingDirectory`.
pub fn safe_current_working_directory(fallback: &str) -> String {
    current_dir().unwrap_or_else(|| fallback.to_owned())
}

/// `env[name]?.trim()`, when it says anything.
fn trimmed<'a>(env: &'a Env, name: &str) -> Option<&'a str> {
    env.get(name)
        .map(|v| sb_js::trim(v))
        .filter(|v| !v.is_empty())
}

/// `resolveLaunchCwd`.
pub fn resolve_launch_cwd(env: &Env, home_dir: &str) -> String {
    trimmed(env, "STRADA_LAUNCH_CWD")
        .map_or_else(|| safe_current_working_directory(home_dir), str::to_owned)
}

const PACKAGE_NAME: &str = "strada-brain";

fn is_strada_package_root(dir: &str) -> bool {
    let Ok(bytes) = std::fs::read(path::join(&[dir, "package.json"])) else {
        return false;
    };
    json::parse(&String::from_utf8_lossy(&bytes)).is_ok_and(|pkg| {
        pkg.get("name")
            .and_then(Value::as_str)
            .is_some_and(|name| *name == PACKAGE_NAME)
    })
}

/// `resolveInstallRoot`: the nearest folder above the module whose `package.json` names this
/// package, else two folders up. Remembered for each module folder.
pub fn resolve_install_root(module_dir: &str) -> String {
    static CACHE: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Mutex::default);
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(cached) = cache.get(module_dir) {
        return cached.clone();
    }
    let mut dir = module_dir.to_owned();
    let root = loop {
        if is_strada_package_root(&dir) {
            break dir;
        }
        let parent = path::dirname(&dir);
        if parent == dir {
            break path::resolve(&[module_dir, "..", ".."], || {
                safe_current_working_directory("/")
            });
        }
        dir = parent;
    };
    cache.insert(module_dir.to_owned(), root.clone());
    root
}

/// The folder of the running program, which is what the module's folder is to the original.
fn program_dir() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|p| p.to_string_lossy().into_owned()))
        .unwrap_or_else(|| ".".to_owned())
}

/// `resolveStradaHome(env, homeDir, cwd, platform)`.
pub fn resolve_strada_home(env: &Env, home_dir: &str, cwd: &str, platform: Platform) -> String {
    if let Some(configured) = trimmed(env, "STRADA_HOME") {
        return if path::is_absolute(configured) {
            configured.to_owned()
        } else {
            path::resolve(&[cwd, configured], || safe_current_working_directory("/"))
        };
    }
    if platform == Platform::Win32 {
        let local = env
            .get("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .cloned()
            .unwrap_or_else(|| path::join(&[home_dir, "AppData", "Local"]));
        return path::join(&[&local, "Strada"]);
    }
    path::join(&[home_dir, ".strada"])
}

/// What `STRADA_SOURCE_CHECKOUT` says, or nothing when it says nothing.
pub fn explicit_source_checkout(env: &Env) -> Option<bool> {
    let raw = trimmed(env, "STRADA_SOURCE_CHECKOUT")?.to_lowercase();
    match raw.as_str() {
        "true" | "1" | "yes" => Some(true),
        "false" | "0" | "no" => Some(false),
        // A value nobody can read is not an instruction.
        _ => None,
    }
}

/// `resolveRuntimePaths`.
pub fn resolve_runtime_paths(options: &RuntimePathOptions) -> RuntimePaths {
    let own_env;
    let env = match &options.env {
        Some(env) => env,
        None => {
            own_env = process_env();
            &own_env
        }
    };
    let install_root = options
        .install_root
        .clone()
        .or_else(|| env.get("STRADA_INSTALL_ROOT").cloned())
        .unwrap_or_else(|| {
            resolve_install_root(&options.module_dir.clone().unwrap_or_else(program_dir))
        });
    let home = options.home_dir.clone().unwrap_or_else(home_dir);
    let platform = options.platform.unwrap_or_else(Platform::current);
    let cwd = options
        .cwd
        .clone()
        .unwrap_or_else(|| resolve_launch_cwd(env, &home));
    let source_checkout = options
        .source_checkout
        .or_else(|| explicit_source_checkout(env))
        .unwrap_or_else(|| Path::new(&path::join(&[&install_root, ".git"])).exists());
    let config_root = if source_checkout {
        install_root.clone()
    } else {
        resolve_strada_home(env, &home, &cwd, platform)
    };
    RuntimePaths {
        install_root,
        config_root,
        source_checkout,
    }
}

/// `resolveDotenvPath`.
pub fn resolve_dotenv_path(options: &RuntimePathOptions) -> String {
    path::join(&[&resolve_runtime_paths(options).config_root, ".env"])
}

/// Why the runtime folder could not be entered; the text is Node's.
#[derive(Debug)]
pub enum RuntimePathsError {
    MissingRoot(String),
    Mkdir {
        path: String,
        source: io::Error,
    },
    Chdir {
        from: String,
        to: String,
        source: io::Error,
    },
}

impl fmt::Display for RuntimePathsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RuntimePathsError::MissingRoot(root) => {
                write!(f, "Source checkout runtime root does not exist: {root}")
            }
            RuntimePathsError::Mkdir { path, source } => {
                write!(f, "{}, mkdir '{path}'", node_fs::reason(source))
            }
            RuntimePathsError::Chdir { from, to, source } => {
                write!(f, "{}, chdir '{from}' -> '{to}'", node_fs::reason(source))
            }
        }
    }
}

impl std::error::Error for RuntimePathsError {}

/// `initializeRuntimeEnvironment`: makes the configuration folder and moves the process there.
pub fn initialize_runtime_environment(
    options: &RuntimePathOptions,
) -> Result<RuntimePaths, RuntimePathsError> {
    let runtime = resolve_runtime_paths(options);
    let root = runtime.config_root.clone();
    let launch_cwd = safe_current_working_directory(&root);

    if runtime.source_checkout && !Path::new(&root).exists() {
        return Err(RuntimePathsError::MissingRoot(root));
    }
    if !runtime.source_checkout {
        node_fs::make_dirs(Path::new(&root)).map_err(|source| RuntimePathsError::Mkdir {
            path: root.clone(),
            source,
        })?;
    }
    if launch_cwd != root {
        std::env::set_current_dir(&root).map_err(|source| RuntimePathsError::Chdir {
            from: launch_cwd,
            to: root,
            source,
        })?;
    }
    Ok(runtime)
}
