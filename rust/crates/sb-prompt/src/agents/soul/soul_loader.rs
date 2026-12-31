//! `agents/soul/soul-loader.ts`: reads and caches the agent personality from `soul.md`.
//!
//! Hot-reloads on file change with a debounce and supports channel-specific overrides, with path
//! traversal protection, symlink resolution and a size limit.

use std::cell::RefCell;
use std::collections::HashMap;
use std::future::ready;
use std::io::Write;
use std::path::Path;
use std::rc::Rc;

use sb_js::dir::{Kind, read_dir_sorted};
use sb_js::{JsString, len16, path, trim};
use sb_log::logger::{Logger, Meta, MetaValue, get_logger};
use sb_log::node_fs::{make_dirs, reason};
use sb_rt::{Thrown, TimerHandle, detach, set_interval, set_timeout, start, uncaught};

use crate::error::PromptError;

const DEFAULT_SOUL_FILE: &str = "soul.md";
const MAX_SOUL_FILE_SIZE: usize = 10 * 1024;
const DEBOUNCE_MS: f64 = 200.0;
const WATCH_INTERVAL_MS: f64 = 1000.0;
/// The longest a timer waits; one set for longer fires at once, which the file poller does not.
const MAX_TIMER_MS: f64 = 2_147_483_647.0;

#[derive(Clone, Debug, Default)]
pub struct SoulLoaderOptions {
    pub soul_file: Option<String>,
    /// Channel to file, in the object's key order.
    pub channel_overrides: Vec<(String, String)>,
    /// How often watched soul files are checked for a change.
    pub watch_interval_ms: Option<f64>,
}

struct State {
    cache: HashMap<String, String>,
    watchers: Vec<TimerHandle>,
    debounce_timers: HashMap<String, TimerHandle>,
    active_profile_name: String,
    profile_names: Vec<String>,
}

pub struct SoulLoader {
    state: RefCell<State>,
    base_path: String,
    soul_file: String,
    channel_overrides: Vec<(String, String)>,
    custom_profiles_dir: String,
    watch_interval_ms: f64,
}

fn logger() -> Result<&'static Logger, PromptError> {
    get_logger().map_err(|e| PromptError::Thrown(e.to_string()))
}

fn meta<const N: usize>(entries: [(&str, MetaValue); N]) -> Option<Meta> {
    Some(entries.into_iter().collect())
}

fn cwd() -> String {
    std::env::current_dir()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn resolve(parts: &[&str]) -> String {
    path::resolve(parts, cwd)
}

/// `await realpath(p)`.
fn realpath(p: &str) -> Option<String> {
    sb_log::node_fs::canonicalize(p)
        .ok()
        .map(|r| r.to_string_lossy().into_owned())
}

/// `await readFile(p, "utf-8")`.
fn read_utf8(p: &str) -> Option<String> {
    std::fs::read(sb_log::node_fs::named(p))
        .ok()
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// `^[a-zA-Z0-9_-]+$`.
fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Whether a profile name is safe for a custom profile; "default" is not one.
fn is_valid_custom_profile_name(name: &str) -> bool {
    name != "default" && is_name(name)
}

/// The `.md` files of a directory, without the ending; `None` when it cannot be read.
fn markdown_names(dir: &str) -> Option<Vec<String>> {
    let entries = read_dir_sorted(dir).ok()?;
    Some(
        entries
            .into_iter()
            .filter(|e| matches!(e.kind, Kind::File))
            .filter_map(|e| e.name.strip_suffix(".md").map(str::to_owned))
            .collect(),
    )
}

/// What a `stat` of a watched file says, as far as a change is told by it.
#[derive(PartialEq)]
enum Seen {
    File([i128; 8]),
    Failed(Option<i32>),
}

#[cfg(unix)]
fn seen(file: &str) -> Seen {
    use std::os::unix::fs::MetadataExt;
    match std::fs::metadata(sb_log::node_fs::named(file)) {
        Ok(m) => Seen::File([
            i128::from(m.mtime()) * 1_000_000_000 + i128::from(m.mtime_nsec()),
            i128::from(m.ctime()) * 1_000_000_000 + i128::from(m.ctime_nsec()),
            i128::from(m.size()),
            i128::from(m.mode()),
            i128::from(m.uid()),
            i128::from(m.gid()),
            i128::from(m.ino()),
            i128::from(m.dev()),
        ]),
        Err(e) => Seen::Failed(e.raw_os_error()),
    }
}

#[cfg(not(unix))]
fn seen(file: &str) -> Seen {
    match std::fs::metadata(sb_log::node_fs::named(file)) {
        Ok(m) => {
            let modified = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos() as i128);
            Seen::File([modified, 0, i128::from(m.len()), 0, 0, 0, 0, 0])
        }
        Err(e) => Seen::Failed(e.raw_os_error()),
    }
}

impl SoulLoader {
    pub fn new(project_path: &str, options: SoulLoaderOptions) -> Rc<Self> {
        Rc::new(SoulLoader {
            state: RefCell::new(State {
                cache: HashMap::new(),
                watchers: Vec::new(),
                debounce_timers: HashMap::new(),
                active_profile_name: "default".to_owned(),
                profile_names: vec!["default".to_owned()],
            }),
            base_path: project_path.to_owned(),
            soul_file: options
                .soul_file
                .unwrap_or_else(|| DEFAULT_SOUL_FILE.to_owned()),
            channel_overrides: options.channel_overrides,
            custom_profiles_dir: path::join(&[project_path, ".strada-memory", "profiles"]),
            watch_interval_ms: options.watch_interval_ms.unwrap_or(WATCH_INTERVAL_MS),
        })
    }

    /// Reads the default and override files and watches those that loaded.
    pub async fn initialize(self: Rc<Self>) -> Result<(), PromptError> {
        let logger = logger()?;

        let default_loaded = start(
            self.clone()
                .load_file("default".to_owned(), self.soul_file.clone()),
        )
        .await?;

        let mut loaded_keys: Vec<String> = Vec::new();
        if default_loaded {
            loaded_keys.push("default".to_owned());
        }
        for (channel, file) in &self.channel_overrides {
            if start(self.clone().load_file(channel.clone(), file.clone())).await? {
                loaded_keys.push(channel.clone());
            }
        }

        if loaded_keys.iter().any(|k| k == "default") {
            self.watch_file("default", &self.soul_file);
        }
        for (channel, file) in &self.channel_overrides {
            if loaded_keys.contains(channel) {
                self.watch_file(channel, file);
            }
        }

        let profiles_dir = resolve(&[&self.base_path, "profiles"]);
        let system = ready(markdown_names(&profiles_dir))
            .await
            .unwrap_or_default();

        let custom = match make_dirs(Path::new(&self.custom_profiles_dir)) {
            Ok(()) => ready(markdown_names(&self.custom_profiles_dir))
                .await
                .unwrap_or_default(),
            Err(_) => Vec::new(),
        };

        // Default first, then system, then custom, each name once.
        let (loaded, profiles) = {
            let mut state = self.state.borrow_mut();
            state.profile_names = vec!["default".to_owned()];
            for name in system.into_iter().chain(custom) {
                if !state.profile_names.contains(&name) {
                    state.profile_names.push(name);
                }
            }
            (state.cache.len(), state.profile_names.len())
        };

        let overrides: Vec<JsString> = self
            .channel_overrides
            .iter()
            .map(|(c, _)| c.as_str().into())
            .collect();
        logger.info(
            "SoulLoader initialized",
            meta([
                ("defaultFile", self.soul_file.as_str().into()),
                ("overrides", overrides.into()),
                ("loaded", (loaded as f64).into()),
                ("profiles", (profiles as f64).into()),
            ]),
        )?;
        Ok(())
    }

    /// The content for a channel; the default's when it has no override.
    pub fn get_content(&self, channel_type: Option<&str>) -> String {
        let state = self.state.borrow();
        if let Some(channel) = channel_type.filter(|c| !c.is_empty())
            && let Some(content) = state.cache.get(channel).filter(|c| !c.is_empty())
        {
            return content.clone();
        }
        state.cache.get("default").cloned().unwrap_or_default()
    }

    /// The name of the active personality profile.
    pub fn get_active_profile(&self) -> String {
        self.state.borrow().active_profile_name.clone()
    }

    /// The available profile names, "default" included.
    pub fn get_profiles(&self) -> Vec<String> {
        self.state.borrow().profile_names.clone()
    }

    pub fn get_channel_overrides(&self) -> Vec<(String, String)> {
        self.channel_overrides.clone()
    }

    /// Stops the file watchers and the debounce timers.
    pub fn shutdown(&self) {
        let (watchers, timers) = {
            let mut state = self.state.borrow_mut();
            state.cache.clear();
            state.active_profile_name = "default".to_owned();
            state.profile_names = vec!["default".to_owned()];
            (
                std::mem::take(&mut state.watchers),
                std::mem::take(&mut state.debounce_timers),
            )
        };
        for watcher in watchers {
            watcher.clear();
        }
        for timer in timers.values() {
            timer.clear();
        }
    }

    /// A path inside the base path, with no symlink leading out of it.
    async fn validate_file_path(
        self: Rc<Self>,
        file_name: String,
    ) -> Result<Option<String>, PromptError> {
        let logger = logger()?;
        let reject = |message: &str| -> Result<Option<String>, PromptError> {
            logger.warn(message, meta([("file", file_name.as_str().into())]))?;
            Ok(None)
        };

        if file_name.contains('\0') {
            return reject("Soul file rejected — null byte in path");
        }
        let drive =
            matches!(file_name.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
        if file_name.starts_with('/') || file_name.starts_with('\\') || drive {
            return reject("Soul file rejected — absolute path not allowed");
        }
        if file_name.contains("..") {
            return reject("Soul file rejected — path traversal detected");
        }

        let file_path = resolve(&[&self.base_path, &file_name]);

        // The base path's own links (macOS `/var` is one).
        let resolved_base = ready(realpath(&resolve(&[&self.base_path])))
            .await
            .unwrap_or_else(|| resolve(&[&self.base_path]));

        let within = |file: &str, base: &str| {
            file == base || file.starts_with(&format!("{base}{}", sb_js::path::SEP))
        };
        if !within(&file_path, &resolved_base) && !within(&file_path, &resolve(&[&self.base_path]))
        {
            return reject("Soul file rejected — outside project directory");
        }

        match ready(realpath(&file_path)).await {
            Some(real) => {
                if !within(&real, &resolved_base) {
                    logger.warn(
                        "Soul file rejected — symlink escapes project directory",
                        meta([
                            ("file", file_name.as_str().into()),
                            ("realPath", real.into()),
                        ]),
                    )?;
                    return Ok(None);
                }
                Ok(Some(real))
            }
            // The file does not exist: the unresolved path.
            None => Ok(Some(file_path)),
        }
    }

    /// The content of a named profile, read without touching the cache.
    pub async fn get_profile_content(
        self: Rc<Self>,
        profile_name: String,
    ) -> Result<Option<String>, PromptError> {
        if !is_name(&profile_name) {
            logger()?.warn(
                "Profile name rejected — invalid characters",
                meta([("profileName", profile_name.as_str().into())]),
            )?;
            return Ok(None);
        }

        if profile_name == "default" {
            return Ok(self.state.borrow().cache.get("default").cloned());
        }

        let file_name = self.resolve_profile_path(&profile_name);
        let Some(valid) = start(self.clone().validate_file_path(file_name)).await? else {
            return Ok(None);
        };

        let Some(content) = ready(read_utf8(&valid)).await else {
            return Ok(None);
        };
        if len16(&content) > MAX_SOUL_FILE_SIZE {
            // A throwing logger is caught by the same `catch`, which answers `null`.
            if let Ok(logger) = logger() {
                let _ = logger.warn(
                    "Profile file rejected — exceeds size limit",
                    meta([
                        ("profileName", profile_name.as_str().into()),
                        ("size", (len16(&content) as f64).into()),
                    ]),
                );
            }
            return Ok(None);
        }
        Ok(Some(trim(&content).to_owned()))
    }

    /// Saves a custom profile to `.strada-memory/profiles/`.
    pub async fn save_profile(
        self: Rc<Self>,
        name: String,
        content: JsString,
    ) -> Result<bool, PromptError> {
        let logger = logger()?;

        if !is_valid_custom_profile_name(&name) {
            logger.warn(
                "Profile save rejected — invalid name",
                meta([("name", name.as_str().into())]),
            )?;
            return Ok(false);
        }

        if content.len() > MAX_SOUL_FILE_SIZE {
            logger.warn(
                "Profile save rejected — exceeds size limit",
                meta([
                    ("name", name.as_str().into()),
                    ("size", (content.len() as f64).into()),
                    ("maxSize", (MAX_SOUL_FILE_SIZE as f64).into()),
                ]),
            )?;
            return Ok(false);
        }

        let valid = start(self.clone().validate_custom_profile_path(&name)).await?;
        let Some(valid) = valid else {
            return Ok(false);
        };

        let written = match make_dirs(Path::new(&self.custom_profiles_dir)) {
            Ok(()) => ready(
                sb_log::node_fs::create(&valid)
                    .and_then(|mut file| file.write_all(content.to_string_lossy().as_bytes())),
            )
            .await
            .map_err(|e| format!("Error: {}, open '{valid}'", reason(&e))),
            Err(e) => Err(format!(
                "Error: {}, mkdir '{}'",
                reason(&e),
                self.custom_profiles_dir
            )),
        };
        match written {
            Ok(()) => {
                {
                    let mut state = self.state.borrow_mut();
                    if !state.profile_names.contains(&name) {
                        state.profile_names.push(name.clone());
                    }
                }
                logger.info(
                    "Custom profile saved",
                    meta([
                        ("name", name.as_str().into()),
                        ("size", (content.len() as f64).into()),
                    ]),
                )?;
                Ok(true)
            }
            Err(error) => {
                logger.warn(
                    "Profile save failed",
                    meta([("name", name.as_str().into()), ("error", error.into())]),
                )?;
                Ok(false)
            }
        }
    }

    /// Deletes a custom profile, never a system one; the active one gives way to "default".
    pub async fn delete_profile(self: Rc<Self>, name: String) -> Result<bool, PromptError> {
        let logger = logger()?;

        if !is_valid_custom_profile_name(&name) {
            logger.warn(
                "Profile delete rejected — invalid name",
                meta([("name", name.as_str().into())]),
            )?;
            return Ok(false);
        }

        if !Path::new(&self.custom_file(&name)).exists() {
            logger.warn(
                "Profile delete rejected — not a custom profile or does not exist",
                meta([("name", name.as_str().into())]),
            )?;
            return Ok(false);
        }

        let valid = start(self.clone().validate_custom_profile_path(&name)).await?;
        let Some(valid) = valid else {
            return Ok(false);
        };

        match ready(sb_log::node_fs::remove_file(&valid)).await {
            Ok(()) => {
                let was_active = {
                    let mut state = self.state.borrow_mut();
                    state.profile_names.retain(|p| *p != name);
                    let was_active = state.active_profile_name == name;
                    if was_active {
                        state.active_profile_name = "default".to_owned();
                    }
                    was_active
                };
                if was_active {
                    start(
                        self.clone()
                            .load_file("default".to_owned(), self.soul_file.clone()),
                    )
                    .await?;
                    logger.info(
                        "Active profile deleted, switched back to default",
                        meta([("name", name.as_str().into())]),
                    )?;
                } else {
                    logger.info(
                        "Custom profile deleted",
                        meta([("name", name.as_str().into())]),
                    )?;
                }
                Ok(true)
            }
            Err(e) => {
                logger.warn(
                    "Profile delete failed",
                    meta([
                        ("name", name.as_str().into()),
                        (
                            "error",
                            format!("Error: {}, unlink '{valid}'", reason(&e)).into(),
                        ),
                    ]),
                )?;
                Ok(false)
            }
        }
    }

    /// Whether the profile is one the user created.
    pub fn is_custom_profile(&self, name: &str) -> bool {
        is_valid_custom_profile_name(name) && Path::new(&self.custom_file(name)).exists()
    }

    fn custom_file(&self, name: &str) -> String {
        path::join(&[&self.custom_profiles_dir, &format!("{name}.md")])
    }

    /// A profile's file relative to the base path; a custom profile wins over a system one.
    fn resolve_profile_path(&self, profile_name: &str) -> String {
        if profile_name == "default" {
            return self.soul_file.clone();
        }
        if Path::new(&self.custom_file(profile_name)).exists() {
            format!(".strada-memory/profiles/{profile_name}.md")
        } else {
            format!("profiles/{profile_name}.md")
        }
    }

    fn validate_custom_profile_path(
        self: Rc<Self>,
        name: &str,
    ) -> impl Future<Output = Result<Option<String>, PromptError>> + 'static {
        self.validate_file_path(format!(".strada-memory/profiles/{name}.md"))
    }

    async fn load_file(
        self: Rc<Self>,
        key: String,
        file_name: String,
    ) -> Result<bool, PromptError> {
        let logger = logger()?;

        let valid = start(self.clone().validate_file_path(file_name.clone())).await?;
        let Some(valid) = valid else {
            return Ok(false);
        };

        let loaded = match ready(read_utf8(&valid)).await {
            Some(content) => {
                let length = len16(&content);
                if length > MAX_SOUL_FILE_SIZE {
                    // What the logger throws here lands in the `catch` below.
                    logger
                        .warn(
                            "Soul file rejected — exceeds size limit",
                            meta([
                                ("file", file_name.as_str().into()),
                                ("size", (length as f64).into()),
                                ("maxSize", (MAX_SOUL_FILE_SIZE as f64).into()),
                            ]),
                        )
                        .map(|()| false)
                } else {
                    self.state
                        .borrow_mut()
                        .cache
                        .insert(key.clone(), trim(&content).to_owned());
                    logger
                        .debug(
                            "Soul file loaded",
                            meta([
                                ("key", key.as_str().into()),
                                ("file", file_name.as_str().into()),
                                ("length", (length as f64).into()),
                            ]),
                        )
                        .map(|()| true)
                }
                .ok()
            }
            None => None,
        };
        if let Some(loaded) = loaded {
            return Ok(loaded);
        }
        if key == "default" {
            logger.warn(
                "Soul file not found, using empty personality",
                meta([("file", file_name.as_str().into())]),
            )?;
            self.state.borrow_mut().cache.insert(key, String::new());
        }
        Ok(false)
    }

    /// Polls the path rather than the file: an editor that saves atomically replaces the file,
    /// and a `stat` of the path sees the replacement, a link's current target, and a file that
    /// is deleted and written again.
    fn watch_file(self: &Rc<Self>, key: &str, file_name: &str) {
        // `fs.watchFile` throws for an interval that is no uint32, and its error is dropped.
        let interval = self.watch_interval_ms;
        if interval.fract() != 0.0 || !(0.0..=f64::from(u32::MAX)).contains(&interval) {
            return;
        }
        let file_path = resolve(&[&self.base_path, file_name]);
        let mut last = seen(&file_path);
        let loader = self.clone();
        let (key, file_name) = (key.to_owned(), file_name.to_owned());
        let watcher = set_interval(interval.min(MAX_TIMER_MS), move || {
            let now = seen(&file_path);
            if now != last {
                last = now;
                loader.changed(&key, &file_name);
            }
        });
        self.state.borrow_mut().watchers.push(watcher);
    }

    /// Debounce: editors fire several events per save.
    fn changed(self: &Rc<Self>, key: &str, file_name: &str) {
        if let Some(existing) = self.state.borrow_mut().debounce_timers.remove(key) {
            existing.clear();
        }
        let loader = self.clone();
        let (reload_key, file_name) = (key.to_owned(), file_name.to_owned());
        let timer = set_timeout(DEBOUNCE_MS, move || {
            loader
                .state
                .borrow_mut()
                .debounce_timers
                .remove(&reload_key);
            let told = logger().and_then(|logger| {
                Ok(logger.info(
                    "Soul file changed, reloading",
                    meta([
                        ("key", reload_key.as_str().into()),
                        ("file", file_name.as_str().into()),
                    ]),
                )?)
            });
            match told {
                Err(error) => uncaught(Thrown(error.to_string())),
                Ok(()) => detach("soul reload", async move {
                    loader
                        .load_file(reload_key, file_name)
                        .await
                        .map(|_| ())
                        .map_err(|e| Thrown(e.to_string()))
                }),
            }
        });
        self.state
            .borrow_mut()
            .debounce_timers
            .insert(key.to_owned(), timer);
    }
}
