//! `daemon/triggers/file-watch-trigger.ts`: file events buffered between ticks, debounced for
//! each path. Only paths and event types reach the task, never content.
//!
//! What `chokidar` does for the original sits behind [`FileWatchBackend`].

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::daemon::daemon_types::{
    FileWatchTriggerDef, ITrigger, TriggerMetadata, TriggerState, TriggerType,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::glob::Picomatch;
use sb_js::json::Value;
use sb_js::{JsString, path, trim};
use sb_log::{Meta, get_logger_safe};
use sb_rt::{Task, TimerHandle, set_timeout};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileEventKind {
    Add,
    Change,
    Unlink,
}

impl FileEventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Change => "change",
            Self::Unlink => "unlink",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Add => "added",
            Self::Change => "changed",
            Self::Unlink => "deleted",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileEvent {
    pub path: String,
    pub event: FileEventKind,
}

/// What the event source reports: the events of `chokidar` the trigger listens for.
#[derive(Clone, Debug)]
pub enum WatchEvent {
    Add(String),
    Change(String),
    Unlink(String),
    Error(String),
    Ready,
}

/// `ignored(path)`.
pub type Ignored = Rc<dyn Fn(&str) -> bool>;

/// The options the original hands to `chokidar.watch`; `ignoreInitial` and `persistent` are
/// always set.
pub struct WatchOptions {
    pub ignored: Ignored,
    /// `Some(0)` watches the directory itself only.
    pub depth: Option<u32>,
}

pub type EventSink = Rc<dyn Fn(WatchEvent)>;

/// A running watch.
pub trait FileWatch {
    /// `close()`: no event follows.
    fn close(&self) -> Task<()>;
}

/// `chokidar.watch`. No event may be reported before `watch` has returned.
pub trait FileWatchBackend {
    fn watch(&self, root: &str, options: WatchOptions, sink: EventSink) -> Rc<dyn FileWatch>;
}

const DEFAULT_DEBOUNCE_MS: f64 = 500.0;
/// Events kept between fires; the summary counts the ones past it.
const MAX_PENDING_EVENTS: usize = 200;
const DEFAULT_IGNORE_PATTERNS: [&str; 2] = ["**/node_modules/**", "**/.git/**"];

fn cwd() -> String {
    std::env::current_dir()
        .map(|dir| dir.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn resolve(p: &str) -> String {
    if cfg!(windows) {
        path::win32::resolve(&[p], cwd)
    } else {
        path::resolve(&[p], cwd)
    }
}

fn relative(from: &str, to: &str) -> String {
    if cfg!(windows) {
        path::win32::relative(from, to, cwd)
    } else {
        path::relative(from, to, cwd)
    }
}

fn is_absolute(p: &str) -> bool {
    if cfg!(windows) {
        path::win32::is_absolute(p)
    } else {
        path::is_absolute(p)
    }
}

fn basename(p: &str) -> &str {
    if cfg!(windows) {
        let p = p.trim_end_matches(['/', '\\']);
        p.rsplit(['/', '\\', ':']).next().unwrap_or(p)
    } else {
        path::basename(p)
    }
}

const SEP: char = if cfg!(windows) { '\\' } else { '/' };

fn matcher(pattern: &str, dot: bool, windows: bool) -> Result<Picomatch, AppError> {
    Picomatch::new(pattern, dot, windows).map_err(|e| {
        let mut error = AppError::new(e.message);
        error.name = format!("{:?}", e.kind);
        error
    })
}

fn any(matchers: &[Picomatch], input: &str) -> bool {
    matchers.iter().any(|m| m.matches(input).unwrap_or(false))
}

/// The `ignore:` globs as the function `chokidar` asks. Read as `.gitignore` reads them: a
/// pattern without a slash names an entry at any depth, one with a slash is anchored at the
/// root, and what lies under an ignored directory is ignored with it.
pub fn build_ignore_matcher(root: &str, patterns: &[String]) -> Result<Ignored, AppError> {
    let mut any_depth = Vec::new();
    let mut anchored = Vec::new();
    for raw in patterns {
        let trimmed = trim(raw);
        let trimmed = trimmed.strip_prefix("./").unwrap_or(trimmed);
        let trimmed = trimmed.trim_end_matches('/');
        let pattern = trimmed.trim_start_matches('/');
        if pattern.is_empty() {
            continue;
        }
        let is_match = matcher(pattern, true, cfg!(windows))?;
        if trimmed.contains('/') {
            anchored.push(is_match);
        } else {
            any_depth.push(is_match);
        }
    }
    let base = resolve(root);
    Ok(Rc::new(move |file_path: &str| {
        let rel = relative(&base, &resolve(file_path));
        if rel.is_empty()
            || rel == ".."
            || rel.starts_with(&format!("..{SEP}"))
            || is_absolute(&rel)
        {
            return false;
        }
        let segments: Vec<&str> = rel.split(SEP).collect();
        segments.iter().enumerate().any(|(i, segment)| {
            let prefix = segments.get(..=i).unwrap_or_default().join("/");
            any(&any_depth, segment) || any(&anchored, &prefix)
        })
    }))
}

#[derive(Default)]
struct Buffer {
    pending_events: Vec<FileEvent>,
    /// Debounced events that found the buffer full.
    overflow_count: u64,
    debounce_timers: HashMap<String, TimerHandle>,
}

struct Inner {
    metadata: RefCell<TriggerMetadata>,
    original_action: JsString,
    debounce_ms: f64,
    pattern_matcher: Option<Picomatch>,
    buffer: RefCell<Buffer>,
    disposed: Cell<bool>,
    /// The watcher's last error, until an event shows that it delivers again.
    last_error: RefCell<Option<String>>,
}

impl Inner {
    fn handle_event(self: &Rc<Self>, file_path: String, event: FileEventKind) {
        if self.disposed.get() {
            return;
        }
        *self.last_error.borrow_mut() = None;
        if let Some(pattern) = &self.pattern_matcher
            && !pattern.matches(basename(&file_path)).unwrap_or(false)
        {
            return;
        }
        let mut buffer = self.buffer.borrow_mut();
        if let Some(existing) = buffer.debounce_timers.get(&file_path) {
            existing.clear();
        }
        let inner = Rc::downgrade(self);
        let path = file_path.clone();
        let timer = set_timeout(self.debounce_ms, move || {
            let Some(inner) = inner.upgrade() else { return };
            let mut buffer = inner.buffer.borrow_mut();
            if !inner.disposed.get() {
                if buffer.pending_events.len() < MAX_PENDING_EVENTS {
                    buffer.pending_events.push(FileEvent {
                        path: path.clone(),
                        event,
                    });
                } else {
                    buffer.overflow_count += 1;
                }
            }
            buffer.debounce_timers.remove(&path);
        });
        buffer.debounce_timers.insert(file_path, timer);
    }

    fn summary(&self) -> Option<JsString> {
        let buffer = self.buffer.borrow();
        let count = buffer.pending_events.len();
        if count == 0 {
            return None;
        }
        let details = buffer
            .pending_events
            .iter()
            .map(|e| format!("{} {}", basename(&e.path), e.event.label()))
            .collect::<Vec<_>>()
            .join(", ");
        let plural = |n: u64| if n == 1 { "" } else { "s" };
        let overflow = match buffer.overflow_count {
            0 => String::new(),
            n => format!("; {n} further change{} not listed", plural(n)),
        };
        let mut out = JsString::from(format!(
            "File changes detected: {count} file{} ({details}{overflow}). Action: ",
            plural(count as u64)
        ));
        out.push(&self.original_action);
        Some(out)
    }
}

pub struct FileWatchTrigger {
    inner: Rc<Inner>,
    watcher: Rc<dyn FileWatch>,
}

impl FileWatchTrigger {
    pub fn new(
        def: &FileWatchTriggerDef,
        backend: &dyn FileWatchBackend,
    ) -> Result<Self, AppError> {
        let pattern_matcher = match def.pattern.as_deref().filter(|p| !p.is_empty()) {
            Some(pattern) => Some(matcher(pattern, false, false)?),
            None => None,
        };
        let mut patterns = def.ignore.clone().unwrap_or_default();
        patterns.extend(DEFAULT_IGNORE_PATTERNS.map(str::to_owned));
        let ignored = build_ignore_matcher(&def.path, &patterns)?;
        let inner = Rc::new(Inner {
            metadata: RefCell::new(TriggerMetadata {
                name: def.base.name.clone(),
                description: def.base.action.clone(),
                r#type: TriggerType::FileWatch,
                cooldown_seconds: def.base.cooldown,
            }),
            original_action: def.base.action.clone(),
            debounce_ms: def.debounce.unwrap_or(DEFAULT_DEBOUNCE_MS),
            pattern_matcher,
            buffer: RefCell::default(),
            disposed: Cell::new(false),
            last_error: RefCell::new(None),
        });

        let options = WatchOptions {
            ignored,
            depth: (def.recursive == Some(false)).then_some(0),
        };
        let weak = Rc::downgrade(&inner);
        let (name, root) = (def.base.name.clone(), def.path.clone());
        let sink: EventSink = Rc::new(move |event| {
            let Some(inner) = weak.upgrade() else { return };
            match event {
                WatchEvent::Add(path) => inner.handle_event(path, FileEventKind::Add),
                WatchEvent::Change(path) => inner.handle_event(path, FileEventKind::Change),
                WatchEvent::Unlink(path) => inner.handle_event(path, FileEventKind::Unlink),
                WatchEvent::Error(message) => {
                    if inner.last_error.borrow().as_ref() != Some(&message) {
                        let mut meta = Meta::new();
                        meta.insert("trigger", Value::String(name.as_str().into()));
                        meta.insert("path", Value::String(root.as_str().into()));
                        meta.insert("error", Value::String(message.as_str().into()));
                        let _ = get_logger_safe().warn(
                            "File-watch trigger watcher error — events may no longer be delivered",
                            Some(meta),
                        );
                    }
                    *inner.last_error.borrow_mut() = Some(message);
                }
                WatchEvent::Ready => {}
            }
        });
        let watcher = backend.watch(&def.path, options, sink);
        Ok(FileWatchTrigger { inner, watcher })
    }

    /// A copy of the buffer.
    pub fn get_pending_events(&self) -> Vec<FileEvent> {
        self.inner.buffer.borrow().pending_events.clone()
    }
}

impl ITrigger for FileWatchTrigger {
    fn metadata(&self) -> TriggerMetadata {
        self.inner.metadata.borrow().clone()
    }

    fn should_fire(&self, _now: f64) -> Result<bool, AppError> {
        Ok(!self.inner.buffer.borrow().pending_events.is_empty())
    }

    fn on_fired(&self, _now: f64) -> Result<(), AppError> {
        if let Some(summary) = self.inner.summary() {
            let mut buffer = self.inner.buffer.borrow_mut();
            buffer.overflow_count = 0;
            buffer.pending_events.clear();
            self.inner.metadata.borrow_mut().description = summary;
        }
        Ok(())
    }

    fn preview_fire_description(&self, _now: f64) -> Option<Result<JsString, AppError>> {
        Some(Ok(self.inner.summary().unwrap_or_else(|| {
            self.inner.metadata.borrow().description.clone()
        })))
    }

    fn pending_file_events(&self) -> Option<Vec<(String, String)>> {
        let events = self.get_pending_events().into_iter();
        Some(
            events
                .map(|e| (e.path, e.event.as_str().to_owned()))
                .collect(),
        )
    }

    fn get_next_run(&self) -> Result<Option<f64>, AppError> {
        Ok(None)
    }

    fn get_state(&self) -> TriggerState {
        // Degraded, not disabled: it is still evaluated.
        if self.inner.last_error.borrow().is_none() {
            TriggerState::Active
        } else {
            TriggerState::BackedOff
        }
    }

    fn dispose(&self) -> Option<LocalFuture<'_, Result<(), AppError>>> {
        let inner = Rc::clone(&self.inner);
        let watcher = Rc::clone(&self.watcher);
        Some(Box::pin(async move {
            inner.disposed.set(true);
            {
                let mut buffer = inner.buffer.borrow_mut();
                for (_, timer) in buffer.debounce_timers.drain() {
                    timer.clear();
                }
            }
            watcher.close().await;
            let mut buffer = inner.buffer.borrow_mut();
            buffer.pending_events.clear();
            buffer.overflow_count = 0;
            Ok(())
        }))
    }
}
