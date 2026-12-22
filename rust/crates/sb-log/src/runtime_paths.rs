//! `common/runtime-paths.ts`: where the install, its configuration and its home are.

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::Path;
use std::sync::{LazyLock, Mutex, PoisonError};

use sb_js::json::{self, Value};
use sb_js::path;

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

/// `process.env`.
pub fn process_env() -> Env {
    std::env::vars_os()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .collect()
}

/// `os.homedir()`: `HOME` when set, empty or not, else the account's.
pub fn home_dir() -> String {
    std::env::var_os("HOME")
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
fn explicit_source_checkout(env: &Env) -> Option<bool> {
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

/// The start of a Node system error, `ENOENT: no such file or directory`.
fn node_reason(e: &io::Error) -> String {
    use io::ErrorKind as Kind;
    match e.kind() {
        Kind::NotFound => "ENOENT: no such file or directory",
        Kind::PermissionDenied => "EACCES: permission denied",
        Kind::AlreadyExists => "EEXIST: file already exists",
        Kind::NotADirectory => "ENOTDIR: not a directory",
        Kind::ReadOnlyFilesystem => "EROFS: read-only file system",
        Kind::StorageFull => "ENOSPC: no space left on device",
        Kind::InvalidFilename => "ENAMETOOLONG: name too long",
        _ => return format!("UNKNOWN: {e}"),
    }
    .to_owned()
}

impl fmt::Display for RuntimePathsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RuntimePathsError::MissingRoot(root) => {
                write!(f, "Source checkout runtime root does not exist: {root}")
            }
            RuntimePathsError::Mkdir { path, source } => {
                write!(f, "{}, mkdir '{path}'", node_reason(source))
            }
            RuntimePathsError::Chdir { from, to, source } => {
                write!(f, "{}, chdir '{from}' -> '{to}'", node_reason(source))
            }
        }
    }
}

impl std::error::Error for RuntimePathsError {}

/// `mkdirSync(path, { recursive: true })`, whose errors Node words differently from the
/// system's: a file in the way of a parent is `ENOTDIR`.
fn make_dirs(dir: &str) -> io::Result<()> {
    std::fs::create_dir_all(dir).map_err(|e| {
        let in_the_way = Path::new(dir)
            .ancestors()
            .skip(1)
            .any(|parent| parent.is_file());
        if in_the_way {
            io::ErrorKind::NotADirectory.into()
        } else {
            e
        }
    })
}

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
        make_dirs(&root).map_err(|source| RuntimePathsError::Mkdir {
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
