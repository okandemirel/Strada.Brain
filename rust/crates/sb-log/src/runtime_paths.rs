//! `common/runtime-paths.ts`: where the install, its configuration and its home are.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::sync::{LazyLock, Mutex, PoisonError, RwLock, RwLockReadGuard};

use sb_js::json::{self, Value};
use sb_js::path;

use crate::node_fs;

/// A process environment, as text.
pub type Env = HashMap<String, String>;

/// `process.env` for what reads it again at each use: a skill may have set a variable since.
#[derive(Clone)]
pub struct LiveEnv(Rc<dyn Fn() -> Env>);

impl LiveEnv {
    pub fn new(read: impl Fn() -> Env + 'static) -> Self {
        LiveEnv(Rc::new(read))
    }

    pub fn now(&self) -> Env {
        (self.0)()
    }

    pub fn get(&self, name: &str) -> Option<String> {
        self.now().remove(name)
    }
}

/// An environment that does not change.
impl From<Env> for LiveEnv {
    fn from(env: Env) -> Self {
        LiveEnv::new(move || env.clone())
    }
}

impl Default for LiveEnv {
    fn default() -> Self {
        Env::new().into()
    }
}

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

/// What was laid over the process environment. The process's own environment is never changed:
/// a reader asks here, and a child is handed the difference.
#[derive(Default)]
struct Laid {
    /// The names whose value differs from the process's own.
    set: BTreeMap<String, String>,
    /// The names that were deleted.
    removed: BTreeSet<String>,
    /// The whole environment as the first lay left it.
    loaded: Option<Env>,
    /// What [`set_env_var`] and [`remove_env_var`] did, in order: `None` is a delete.
    changed: Vec<(String, Option<String>)>,
}

/// Whether two names are the same variable: to Windows, and so to its `process.env`, letter case
/// says nothing.
pub fn same_name(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

impl Laid {
    fn is_removed(&self, name: &str) -> bool {
        self.removed.iter().any(|gone| same_name(gone, name))
    }
}

static LAID: LazyLock<RwLock<Laid>> = LazyLock::new(RwLock::default);

fn laid() -> RwLockReadGuard<'static, Laid> {
    LAID.read().unwrap_or_else(PoisonError::into_inner)
}

/// From here on the process environment is `env`, which the program built over its own: what
/// `process.env` holds in the original once a `.env` was loaded. `removed` are the names that
/// were deleted from it.
pub fn lay_env(env: &Env, removed: &[String]) {
    let set = env
        .iter()
        .filter(|(name, value)| {
            let own = std::env::var_os(name);
            own.as_ref().map(|v| v.to_string_lossy()).as_deref() != Some(value.as_str())
        })
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    let mut laid = LAID.write().unwrap_or_else(PoisonError::into_inner);
    laid.set = set;
    laid.removed.extend(removed.iter().cloned());
    laid.removed
        .retain(|name| !env.keys().any(|given| same_name(given, name)));
    if laid.loaded.is_none() {
        let loaded = text_env(vars_of(&laid));
        laid.loaded = Some(loaded);
    }
}

/// `process.env[name] = value`, after the program started. [`loaded_env`] and the values of the
/// start stay what they were.
pub fn set_env_var(name: &str, value: &str) {
    let mut laid = LAID.write().unwrap_or_else(PoisonError::into_inner);
    // The spelling already there stays.
    let name = vars_of(&laid)
        .into_iter()
        .map(|(given, _)| given.to_string_lossy().into_owned())
        .find(|given| same_name(given, name))
        .unwrap_or_else(|| name.to_owned());
    laid.removed.retain(|gone| !same_name(gone, &name));
    laid.set.insert(name.clone(), value.to_owned());
    tell_zone(&name, Some(value));
    laid.changed.push((name, Some(value.to_owned())));
}

/// `delete process.env[name]`.
pub fn remove_env_var(name: &str) {
    let mut laid = LAID.write().unwrap_or_else(PoisonError::into_inner);
    laid.set.retain(|given, _| !same_name(given, name));
    laid.removed.insert(name.to_owned());
    tell_zone(name, None);
    laid.changed.push((name.to_owned(), None));
}

/// Node takes the process's zone again whenever its `TZ` is set or deleted.
fn tell_zone(name: &str, value: Option<&str>) {
    if name == "TZ" {
        sb_js::date::set_process_tz(value);
    }
}

/// Writes what [`set_env_var`] and [`remove_env_var`] did since the last call into `env`, the map
/// the program keeps of `process.env`.
pub fn replay_env_changes(env: &mut Env) {
    let changed = {
        let mut laid = LAID.write().unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut laid.changed)
    };
    for (name, value) in changed {
        env.retain(|given, _| !same_name(given, &name));
        if let Some(value) = value {
            env.insert(name, value);
        }
    }
}

fn vars_of(laid: &Laid) -> Vec<(OsString, OsString)> {
    let mut added = laid.set.clone();
    let mut vars: Vec<(OsString, OsString)> = std::env::vars_os()
        .filter_map(|(name, value)| {
            let text = name.to_string_lossy();
            if laid.is_removed(&text) {
                return None;
            }
            let laid_as = added.keys().find(|k| same_name(k, &text)).cloned();
            let value = laid_as
                .and_then(|k| added.remove(&k))
                .map_or(value, OsString::from);
            Some((name, value))
        })
        .collect();
    vars.extend(added.into_iter().map(|(k, v)| (k.into(), v.into())));
    vars
}

/// A name that stands there twice has its first value.
fn text_env(vars: Vec<(OsString, OsString)>) -> Env {
    let mut env = Env::new();
    for (name, value) in vars {
        env.entry(name.to_string_lossy().into_owned())
            .or_insert_with(|| value.to_string_lossy().into_owned());
    }
    env
}

/// `process.env` as a list, for a child or a store that takes all of it.
pub fn env_vars() -> Vec<(OsString, OsString)> {
    vars_of(&laid())
}

/// `process.env`.
pub fn process_env() -> Env {
    text_env(env_vars())
}

/// Gives a child that inherits this process's environment what `process.env` differs in. Call it
/// before the variables a site sets itself. Node hands the environment on as text: bytes that
/// are not UTF-8 become U+FFFD.
pub fn apply_env(command: &mut Command) {
    for (name, value) in std::env::vars_os() {
        if name.to_str().is_none() || value.to_str().is_none() {
            command.env_remove(&name);
            command.env(&*name.to_string_lossy(), &*value.to_string_lossy());
        }
    }
    let laid = laid();
    command.envs(&laid.set);
    for name in &laid.removed {
        command.env_remove(name);
    }
}

/// `process.env[name]`.
pub fn env_var_os(name: &str) -> Option<OsString> {
    let laid = laid();
    if laid.is_removed(name) {
        return None;
    }
    match laid.set.iter().find(|(given, _)| same_name(given, name)) {
        Some((_, value)) => Some(value.into()),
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
    std::env::var_os(name)
}

/// The value right after the first `.env` was loaded: what a module of the original keeps when it
/// reads a variable as it is imported, whatever is loaded later.
pub fn loaded_env_var_os(name: &str) -> Option<OsString> {
    match &laid().loaded {
        Some(loaded) => loaded
            .iter()
            .find(|(given, _)| same_name(given, name))
            .map(|(_, value)| value.into()),
        None => std::env::var_os(name),
    }
}

/// The whole environment right after the first `.env` was loaded, once one was laid: from then on
/// no `.env` is to be read again but by the reload after the setup.
pub fn loaded_env() -> Option<Env> {
    laid().loaded.clone()
}

/// `os.homedir()`: `HOME` when set, empty or not, else the account's. On Windows it is
/// `USERPROFILE` that counts.
pub fn home_dir() -> String {
    env_var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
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
    let Ok(bytes) = std::fs::read(path::named(&path::join(&[dir, "package.json"]))) else {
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
        .unwrap_or_else(|| path::named(&path::join(&[&install_root, ".git"])).exists());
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
                let at = format!("mkdir '{path}'");
                write!(f, "{}, {}", node_fs::reason(source), node_fs::call(&at))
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

    if runtime.source_checkout && !path::named(&root).exists() {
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

#[cfg(test)]
mod tests {
    use super::text_env;

    /// As `process.env` of a Node started with `ZZ_A=1` and `ZZ_A=2`.
    #[test]
    fn a_name_that_stands_twice_has_its_first_value() {
        let vars = ["1", "2"].map(|value| ("ZZ_A".into(), value.into()));
        let env = text_env(vars.into());
        assert_eq!(env.get("ZZ_A").map(String::as_str), Some("1"));
    }
}
