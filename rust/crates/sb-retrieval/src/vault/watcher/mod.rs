//! `watcher.ts`: debounced, batched change notices for one vault root. What `chokidar` does for
//! the original sits behind [`WatchBackend`]; [`NativeBackend`] is the product's.

mod gate;
#[cfg(target_os = "macos")]
mod kqueue;
mod native;

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::future::Future;
use std::pin::Pin;
use std::rc::{Rc, Weak};

use sb_contracts::AppError;
use sb_js::json::Value;
use sb_log::{Meta, get_logger_safe};
use sb_rt::{Task, TimerHandle, set_timeout, start};

use super::node;
use super::path_policy::{
    has_symlink_ancestor, is_ignored_vault_path, is_potentially_indexable_vault_path,
};

pub use native::NativeBackend;

const IGNORE_SEGMENTS: [&str; 9] = [
    "Library",
    "Temp",
    "Logs",
    "obj",
    "bin",
    ".git",
    "node_modules",
    ".strada",
    ".obsidian",
];
const WATCH_SETTLE_MS: f64 = 50.0;
const WATCH_READY_TIMEOUT_MS: f64 = 30_000.0;

/// `IGNORE_REGEX.test('/' + rel)`.
fn matches_ignore_pattern(rel: &str) -> bool {
    rel.split('/').any(|part| IGNORE_SEGMENTS.contains(&part))
}

/// What the event source reports, `chokidar`'s events the watcher listens for.
#[derive(Clone, Debug)]
pub enum WatchEvent {
    Add(String),
    Change(String),
    Unlink(String),
    Error {
        code: Option<String>,
        message: String,
    },
    Ready,
}

pub type EventSink = Rc<dyn Fn(WatchEvent)>;

/// `ignored(path, stats)`: the second argument is `stats?.isFile()`.
pub type Ignored = Rc<dyn Fn(&str, Option<bool>) -> bool>;

/// The options the original hands to `chokidar.watch`; `ignoreInitial` is always set and
/// `followSymlinks` always unset.
pub struct WatchOptions {
    pub use_polling: bool,
    pub interval: Option<f64>,
    pub ignored: Ignored,
}

/// A running watch.
pub trait WatchHandle {
    /// `close()`: no event follows.
    fn close(&self) -> Task<()>;
    /// `getWatched()`: each directory with its sorted entry names.
    fn watched(&self) -> Vec<(String, Vec<String>)>;
}

/// `chokidar.watch`. No event may be reported before `watch` has returned.
pub trait WatchBackend {
    fn watch(&self, root: &str, options: WatchOptions, sink: EventSink) -> Rc<dyn WatchHandle>;
}

/// `onBatch`. A callback that returns nothing is a future that is ready at once.
pub type OnBatch = Rc<dyn Fn(Vec<String>) -> BatchRun>;

/// What [`OnBatch`] returns.
pub type BatchRun = Pin<Box<dyn Future<Output = Result<(), AppError>>>>;

pub struct VaultWatcherOptions {
    pub root: String,
    pub debounce_ms: f64,
    pub on_batch: OnBatch,
    pub poll_interval_ms: Option<f64>,
    pub max_wait_ms: Option<f64>,
    pub ready_timeout_ms: Option<f64>,
}

/// `defaultPollIntervalMs`: zero, which is native events, unless the variable says otherwise.
fn default_poll_interval_ms() -> f64 {
    let raw = poll_interval_variable();
    if raw.is_empty() {
        return 0.0;
    }
    let parsed = sb_js::number::parse_int(&raw, 10);
    if parsed.is_finite() && parsed > 0.0 {
        parsed
    } else {
        0.0
    }
}

/// `Math.max` and `Math.min`: NaN wins.
fn math_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

fn math_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}

fn poll_interval_variable() -> String {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(value) = POLL_VARIABLE.with_borrow(Clone::clone) {
        return value;
    }
    std::env::var_os("VAULT_WATCH_POLL_INTERVAL_MS")
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    static POLL_VARIABLE: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Stands in for `VAULT_WATCH_POLL_INTERVAL_MS` on this thread; empty is unset.
#[cfg(any(test, feature = "test-hooks"))]
pub fn set_poll_variable(value: Option<&str>) {
    POLL_VARIABLE.set(value.map(str::to_owned));
}

struct Inner {
    opts: VaultWatcherOptions,
    backend: Rc<dyn WatchBackend>,
    watcher: RefCell<Option<Rc<dyn WatchHandle>>>,
    dirty: RefCell<BTreeSet<String>>,
    timer: RefCell<Option<TimerHandle>>,
    draining: Cell<bool>,
    pending_drain: Cell<bool>,
    first_scheduled_at: Cell<Option<f64>>,
    stopped: Cell<bool>,
    watch_errors: Cell<u32>,
    on_ready: RefCell<Option<Box<dyn FnOnce()>>>,
    root_is_file: Cell<bool>,
}

#[derive(Clone)]
pub struct VaultWatcher(Rc<Inner>);

impl VaultWatcher {
    pub fn new(opts: VaultWatcherOptions) -> Self {
        Self::with_backend(opts, Rc::new(NativeBackend::new()))
    }

    pub fn with_backend(opts: VaultWatcherOptions, backend: Rc<dyn WatchBackend>) -> Self {
        VaultWatcher(Rc::new(Inner {
            opts,
            backend,
            watcher: RefCell::new(None),
            dirty: RefCell::default(),
            timer: RefCell::new(None),
            draining: Cell::new(false),
            pending_drain: Cell::new(false),
            first_scheduled_at: Cell::new(None),
            stopped: Cell::new(false),
            watch_errors: Cell::new(0),
            on_ready: RefCell::new(None),
            root_is_file: Cell::new(false),
        }))
    }

    pub async fn start(&self) {
        let inner = &self.0;
        if inner.watcher.borrow().is_some() {
            return;
        }
        let poll_interval = inner
            .opts
            .poll_interval_ms
            .unwrap_or_else(default_poll_interval_ms);
        let root_stats = std::future::ready(node::lstat(&inner.opts.root)).await;
        let root_is_file = root_stats.is_ok_and(|stats| stats.is_file());
        inner.root_is_file.set(root_is_file);
        let root = inner.opts.root.clone();
        let ignored: Ignored = Rc::new(move |abs_path, is_file| {
            let rel = node::relative(&root, abs_path).replace('\\', "/");
            if rel.is_empty() || rel.starts_with("..") {
                return false;
            }
            if matches_ignore_pattern(&rel) {
                return true;
            }
            if root_is_file {
                return false;
            }
            is_file == Some(true) && !is_potentially_indexable_vault_path(&rel)
        });
        let weak = Rc::downgrade(inner);
        let sink: EventSink = Rc::new(move |event| Self::on_event(&weak, event));
        let handle = inner.backend.watch(
            &inner.opts.root,
            WatchOptions {
                use_polling: poll_interval > 0.0,
                interval: (poll_interval > 0.0).then_some(poll_interval),
                ignored,
            },
            sink,
        );
        *inner.watcher.borrow_mut() = Some(handle);
        self.wait_for_ready().await;
    }

    fn on_event(weak: &Weak<Inner>, event: WatchEvent) {
        let Some(inner) = weak.upgrade() else {
            return;
        };
        let watcher = VaultWatcher(inner);
        match event {
            WatchEvent::Add(path) | WatchEvent::Change(path) | WatchEvent::Unlink(path) => {
                drop(start(watcher.enqueue(path)));
            }
            WatchEvent::Error { code, message } => watcher.on_watch_error(code, &message),
            WatchEvent::Ready => {
                let waiting = watcher.0.on_ready.borrow_mut().take();
                if let Some(waiting) = waiting {
                    waiting();
                }
            }
        }
    }

    async fn enqueue(self, abs_path: String) {
        let root = &self.0.opts.root;
        let rel = if self.0.root_is_file.get() {
            node::basename(root).to_owned()
        } else {
            node::relative(root, &abs_path).replace('\\', "/")
        };
        if !start(self.clone().should_ingest(rel.clone(), abs_path)).await {
            return;
        }
        self.0.dirty.borrow_mut().insert(rel);
        self.schedule_drain_now();
    }

    async fn should_ingest(self, rel: String, abs_path: String) -> bool {
        if matches_ignore_pattern(&rel)
            || is_ignored_vault_path(&rel)
            || !is_potentially_indexable_vault_path(&rel)
        {
            return false;
        }
        if !self.0.root_is_file.get() {
            let root = self.0.opts.root.clone();
            let under_link =
                start(async move { has_symlink_ancestor(&root, &abs_path).await }).await;
            if under_link {
                let mut meta = Meta::new();
                meta.insert("op", Value::from("watcher-skip-symlink"));
                meta.insert("path", Value::from(rel.as_str()));
                let _ = get_logger_safe().warn(
                    "[VaultWatcher] skipping event under symlinked directory",
                    Some(meta),
                );
                return false;
            }
        }
        true
    }

    fn on_watch_error(&self, code: Option<String>, message: &str) {
        let inner = &self.0;
        inner.watch_errors.set(inner.watch_errors.get() + 1);
        let mut detail = Meta::new();
        detail.insert("op", Value::from("watcher-error"));
        detail.insert("root", Value::from(inner.opts.root.as_str()));
        if let Some(code) = code {
            detail.insert("code", Value::from(code.as_str()));
        }
        detail.insert("error", Value::from(message));
        if inner.watch_errors.get() == 1 {
            let _ = get_logger_safe().warn(
                "[VaultWatcher] file watching is degraded; changes under this root may not be reindexed until the next sync (raise the OS watch limit or set VAULT_WATCH_POLL_INTERVAL_MS)",
                Some(detail),
            );
        } else {
            detail.insert("count", Value::from(f64::from(inner.watch_errors.get())));
            let _ = get_logger_safe().debug("[VaultWatcher] further watcher error", Some(detail));
        }
    }

    fn wait_for_ready(&self) -> Task<()> {
        let timeout_ms = self
            .0
            .opts
            .ready_timeout_ms
            .unwrap_or(WATCH_READY_TIMEOUT_MS);
        let done: Task<()> = Task::pending();
        let resolve = done.clone();
        let root = self.0.opts.root.clone();
        let timeout = set_timeout(timeout_ms, move || {
            let mut meta = Meta::new();
            meta.insert("op", Value::from("watcher-ready-timeout"));
            meta.insert("root", Value::from(root.as_str()));
            meta.insert("timeoutMs", Value::from(timeout_ms));
            let _ = get_logger_safe().warn(
                "[VaultWatcher] initial scan did not report ready in time; continuing without waiting",
                Some(meta),
            );
            resolve.settle(());
        });
        timeout.unref();
        let resolve = done.clone();
        *self.0.on_ready.borrow_mut() = Some(Box::new(move || {
            timeout.clear();
            set_timeout(WATCH_SETTLE_MS, move || resolve.settle(()));
        }));
        done
    }

    fn schedule_drain_now(&self) {
        let inner = &self.0;
        let now = sb_rt::date_now() as f64;
        let first = inner.first_scheduled_at.get().unwrap_or(now);
        inner.first_scheduled_at.set(Some(first));
        if let Some(timer) = inner.timer.borrow_mut().take() {
            timer.clear();
        }
        let debounce = inner.opts.debounce_ms;
        let max_wait = inner
            .opts
            .max_wait_ms
            .unwrap_or_else(|| math_max(debounce * 5.0, 5000.0));
        let elapsed = now - first;
        let wait = math_max(0.0, math_min(debounce, max_wait - elapsed));
        let watcher = self.clone();
        let timer = set_timeout(wait, move || {
            drop(start(watcher.drain()));
        });
        *inner.timer.borrow_mut() = Some(timer);
    }

    async fn drain(self) {
        let inner = &self.0;
        if inner.draining.get() {
            inner.pending_drain.set(true);
            return;
        }
        *inner.timer.borrow_mut() = None;
        inner.first_scheduled_at.set(None);
        let mut batch: Vec<String> = std::mem::take(&mut *inner.dirty.borrow_mut())
            .into_iter()
            .collect();
        batch.sort_by(|a, b| sb_js::cmp16(a, b));
        if batch.is_empty() {
            return;
        }
        inner.draining.set(true);
        if let Err(error) = start((inner.opts.on_batch)(batch)).await {
            let mut meta = Meta::new();
            meta.insert("error", Value::from(error.message.as_str()));
            let _ = get_logger_safe().warn("[VaultWatcher] onBatch threw", Some(meta));
        }
        inner.draining.set(false);
        if !inner.stopped.get() && (inner.pending_drain.get() || !inner.dirty.borrow().is_empty()) {
            inner.pending_drain.set(false);
            self.schedule_drain_now();
        }
    }

    pub async fn stop(&self) {
        let inner = &self.0;
        inner.stopped.set(true);
        if let Some(timer) = inner.timer.borrow_mut().take() {
            timer.clear();
        }
        let watcher = inner.watcher.borrow().clone();
        if let Some(watcher) = watcher {
            watcher.close().await;
            *inner.watcher.borrow_mut() = None;
        }
        let pending = !inner.dirty.borrow().is_empty();
        if pending && !inner.draining.get() {
            start(self.clone().drain()).await;
        }
    }

    /// The private `dirty.add` the original's scheduling tests use.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn add_dirty(&self, rel: &str) {
        self.0.dirty.borrow_mut().insert(rel.to_owned());
    }

    /// The private `scheduleDrain`.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn schedule_drain(&self) {
        self.schedule_drain_now();
    }

    /// The private `watcher.getWatched()`.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn watched(&self) -> Vec<(String, Vec<String>)> {
        self.0
            .watcher
            .borrow()
            .as_ref()
            .map(|watcher| watcher.watched())
            .unwrap_or_default()
    }
}
