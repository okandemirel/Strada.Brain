//! The event source the product uses: `chokidar` as the watcher sees it. The operating system
//! says where something happened; what happened is read off the tracked tree, so the events are
//! the same however the system groups or repeats its notices.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::future::poll_fn;
use std::path::Path;
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Poll, Waker};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use sb_rt::{Task, set_immediate, set_interval, set_timeout, start};

use super::super::node;
use super::{EventSink, Ignored, WatchBackend, WatchEvent, WatchHandle, WatchOptions};

/// `atomic`: how long an `unlink` is held back when native events are used.
const ATOMIC_MS: f64 = 100.0;
/// `fs.watchFile`'s interval when none is given.
const DEFAULT_POLL_MS: f64 = 5007.0;
/// macOS delivers a whole tree from one watch; elsewhere each directory has its own.
const RECURSIVE: bool = cfg!(target_os = "macos");

#[derive(Default)]
pub struct NativeBackend {
    #[cfg(any(test, feature = "test-hooks"))]
    refuse: Option<(String, String)>,
}

impl NativeBackend {
    pub fn new() -> Self {
        Self::default()
    }

    /// Every directory watch is refused with this code and message, as at the system's limit.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn refusing(code: &str, message: &str) -> Self {
        NativeBackend {
            refuse: Some((code.to_owned(), message.to_owned())),
        }
    }

    fn refusal(&self) -> Option<(String, String)> {
        #[cfg(any(test, feature = "test-hooks"))]
        {
            self.refuse.clone()
        }
        #[cfg(not(any(test, feature = "test-hooks")))]
        {
            None
        }
    }
}

/// The variables `chokidar` itself obeys.
fn polling_override(options: &WatchOptions) -> (bool, Option<f64>) {
    let mut polling = options.use_polling;
    let mut interval = options.interval;
    if let Some(raw) = std::env::var_os("CHOKIDAR_USEPOLLING") {
        let lower = sb_js::to_lower_case(&raw.to_string_lossy());
        polling = match lower.as_str() {
            "false" | "0" => false,
            "true" | "1" => true,
            other => !other.is_empty(),
        };
    }
    if let Some(raw) = std::env::var_os("CHOKIDAR_INTERVAL")
        && !raw.is_empty()
    {
        interval = Some(sb_js::number::parse_int(&raw.to_string_lossy(), 10));
    }
    (polling, interval)
}

/// `/\..*\.(sw[px])$|~$|\.subl.*\.tmp/`, editors' scratch files.
fn is_scratch_path(path: &str) -> bool {
    let swap = [".swp", ".swx"].iter().any(|suffix| {
        path.strip_suffix(suffix)
            .is_some_and(|head| head.contains('.'))
    });
    let sublime = path
        .split_once(".subl")
        .is_some_and(|(_, after)| after.contains(".tmp"));
    swap || path.ends_with('~') || sublime
}

#[derive(Clone, PartialEq)]
enum Entry {
    File { mtime: f64, size: u64, inode: u64 },
    Link { target: String },
    Dir,
}

#[cfg(unix)]
fn inode(metadata: &std::fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::ino(metadata)
}

#[cfg(not(unix))]
fn inode(_: &std::fs::Metadata) -> u64 {
    0
}

#[cfg(unix)]
fn readable(metadata: &std::fs::Metadata) -> bool {
    std::os::unix::fs::PermissionsExt::mode(&metadata.permissions()) & 0o400 != 0
}

#[cfg(not(unix))]
fn readable(_: &std::fs::Metadata) -> bool {
    true
}

/// `chokidar`'s test for an event on a file it already has.
fn counts_as_change(metadata: &std::fs::Metadata) -> bool {
    let accessed = metadata
        .accessed()
        .ok()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0.0, |at| at.as_secs_f64() * 1000.0);
    accessed == 0.0 || accessed <= node::mtime_ms(metadata)
}

fn file_entry(metadata: &std::fs::Metadata) -> Entry {
    Entry::File {
        mtime: node::mtime_ms(metadata),
        size: metadata.len(),
        inode: inode(metadata),
    }
}

/// The notices of the system's thread, handed to the one thread that owns the state.
#[derive(Default)]
struct Inbox {
    queue: VecDeque<notify::Result<Event>>,
    waker: Option<Waker>,
    closed: bool,
}

type SharedInbox = Arc<Mutex<Inbox>>;

fn deliver(inbox: &SharedInbox, notice: Option<notify::Result<Event>>) {
    let waker = {
        let mut inbox = inbox.lock().unwrap_or_else(PoisonError::into_inner);
        match notice {
            Some(notice) => inbox.queue.push_back(notice),
            None => inbox.closed = true,
        }
        inbox.waker.take()
    };
    if let Some(waker) = waker {
        waker.wake();
    }
}

struct Source {
    root: String,
    ignored: Ignored,
    sink: EventSink,
    scratch_ignored: bool,
    refusal: Option<(String, String)>,
    watcher: RefCell<Option<RecommendedWatcher>>,
    inbox: SharedInbox,
    /// Directory to entries.
    dirs: RefCell<BTreeMap<String, BTreeMap<String, Entry>>>,
    /// The root when it is not a directory.
    single: RefCell<Option<Entry>>,
    live: Cell<bool>,
    closed: Cell<bool>,
    ticker: RefCell<Option<sb_rt::TimerHandle>>,
}

impl Source {
    fn emit(&self, event: WatchEvent) {
        if !self.closed.get() {
            (self.sink)(event);
        }
    }

    /// An `add`, `change` or `unlink`: none during the initial scan.
    fn changed(self: &Rc<Self>, event: WatchEvent) {
        if !self.live.get() {
            return;
        }
        if self.scratch_ignored && matches!(event, WatchEvent::Unlink(_)) {
            let source = self.clone();
            set_timeout(ATOMIC_MS, move || source.emit(event));
        } else {
            self.emit(event);
        }
    }

    fn skipped(&self, path: &str, is_file: Option<bool>) -> bool {
        (self.scratch_ignored && is_scratch_path(path)) || (self.ignored)(path, is_file)
    }

    fn watch(&self, path: &str, mode: RecursiveMode) {
        if let Some((code, message)) = self.refusal.clone() {
            self.emit(WatchEvent::Error {
                code: Some(code),
                message,
            });
            return;
        }
        let failed = self
            .watcher
            .borrow_mut()
            .as_mut()
            .and_then(|watcher| watcher.watch(Path::new(path), mode).err());
        if let Some(error) = failed {
            self.failed(&error, path);
        }
    }

    /// `_handleError`: a path that is gone is no error.
    fn failed(&self, error: &notify::Error, path: &str) {
        let (code, reason) = match &error.kind {
            notify::ErrorKind::PathNotFound => return,
            notify::ErrorKind::MaxFilesWatch => (
                Some("ENOSPC"),
                "System limit for number of file watchers reached".to_owned(),
            ),
            notify::ErrorKind::Io(io) => match io.kind() {
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => return,
                std::io::ErrorKind::PermissionDenied => {
                    (Some("EACCES"), "permission denied".to_owned())
                }
                _ => (None, io.to_string()),
            },
            _ => (None, error.to_string()),
        };
        let message = match code {
            Some(code) => format!("{code}: {reason}, watch '{path}'"),
            None => reason,
        };
        self.emit(WatchEvent::Error {
            code: code.map(str::to_owned),
            message,
        });
    }

    /// Drops a directory and everything tracked in it, with an `unlink` for each file.
    fn forget(self: &Rc<Self>, dir: &str) {
        let Some(entries) = self.dirs.borrow_mut().remove(dir) else {
            return;
        };
        if !RECURSIVE && let Some(watcher) = self.watcher.borrow_mut().as_mut() {
            // The system drops the watch of a removed directory by itself.
            let _ = watcher.unwatch(Path::new(dir));
        }
        for (name, entry) in entries {
            let path = node::join(&[dir, &name]);
            match entry {
                Entry::Dir => self.forget(&path),
                _ => self.changed(WatchEvent::Unlink(path)),
            }
        }
    }

    /// Reads one tracked directory again and reports the difference. Directories that are new
    /// are added to `found`. `touched` is the path the system named.
    fn scan(self: &Rc<Self>, dir: &str, touched: Option<&str>, found: &mut Vec<String>) {
        if !self.dirs.borrow().contains_key(dir) {
            return;
        }
        let listing = match std::fs::read_dir(dir) {
            Ok(listing) => listing,
            Err(error) => {
                if error.kind() == std::io::ErrorKind::PermissionDenied {
                    self.emit(WatchEvent::Error {
                        code: Some("EACCES".to_owned()),
                        message: format!("EACCES: permission denied, scandir '{dir}'"),
                    });
                } else {
                    self.forget(dir);
                }
                return;
            }
        };
        let mut names: Vec<String> = listing
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort_by(|a, b| sb_js::cmp16(a, b));

        let mut current = BTreeMap::new();
        let mut events = Vec::new();
        let previous = self.dirs.borrow().get(dir).cloned().unwrap_or_default();
        for name in names {
            let path = node::join(&[dir, &name]);
            let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            let kind = metadata.file_type();
            if self.skipped(&path, Some(metadata.is_file())) {
                continue;
            }
            let entry = if kind.is_symlink() {
                match node::realpath(&path) {
                    Ok(target) => Entry::Link { target },
                    Err(_) => continue,
                }
            } else if kind.is_dir() {
                Entry::Dir
            } else if readable(&metadata) {
                file_entry(&metadata)
            } else {
                continue;
            };
            match previous.get(&name) {
                None if entry == Entry::Dir => found.push(path.clone()),
                None => events.push(WatchEvent::Add(path.clone())),
                Some(before) if *before != entry => match (before, &entry) {
                    (Entry::Dir, Entry::Dir) => {}
                    (Entry::Dir, _) => events.push(WatchEvent::Add(path.clone())),
                    (_, Entry::Dir) => {
                        events.push(WatchEvent::Unlink(path.clone()));
                        found.push(path.clone());
                    }
                    _ => events.push(WatchEvent::Change(path.clone())),
                },
                Some(Entry::File { .. })
                    if touched == Some(path.as_str()) && counts_as_change(&metadata) =>
                {
                    events.push(WatchEvent::Change(path.clone()));
                }
                Some(_) => {}
            }
            current.insert(name, entry);
        }
        let mut gone_dirs = Vec::new();
        for (name, before) in &previous {
            let path = node::join(&[dir, name]);
            let after = current.get(name);
            if *before == Entry::Dir && after != Some(&Entry::Dir) {
                gone_dirs.push(path);
            } else if after.is_none() {
                events.push(WatchEvent::Unlink(path));
            }
        }
        self.dirs.borrow_mut().insert(dir.to_owned(), current);
        for gone in gone_dirs {
            self.forget(&gone);
        }
        for event in events {
            self.changed(event);
        }
    }

    /// Starts tracking a directory: the watch is set before the reading, so nothing falls
    /// between the two.
    fn adopt(self: &Rc<Self>, dir: &str, found: &mut Vec<String>) {
        self.dirs
            .borrow_mut()
            .insert(dir.to_owned(), BTreeMap::new());
        if !RECURSIVE {
            self.watch(dir, RecursiveMode::NonRecursive);
        }
        self.scan(dir, None, found);
    }

    fn adopt_all(self: &Rc<Self>, mut found: Vec<String>) {
        while let Some(dir) = found.pop() {
            self.adopt(&dir, &mut found);
        }
    }

    /// Looks at the root itself, which may appear, go or change its kind.
    fn refresh_root(self: &Rc<Self>, touched: bool) {
        let metadata = std::fs::symlink_metadata(&self.root).ok();
        let is_dir = metadata.as_ref().is_some_and(|m| m.is_dir());
        if is_dir {
            let known = self.dirs.borrow().contains_key(&self.root);
            if !known && !self.skipped(&self.root, Some(false)) {
                let mut found = vec![self.root.clone()];
                if self.live.get() {
                    self.adopt_all(found);
                } else {
                    // The initial scan takes the rest, a directory at a time.
                    let dir = found.pop().unwrap_or_default();
                    self.adopt(&dir, &mut found);
                }
            }
        } else {
            self.forget(&self.root);
        }
        let now = metadata
            .as_ref()
            .filter(|m| !m.is_dir() && !self.skipped(&self.root, Some(m.is_file())))
            .map(file_entry);
        let before = self.single.replace(now.clone());
        let root = self.root.clone();
        match (before, now) {
            (None, Some(_)) => self.changed(WatchEvent::Add(root)),
            (Some(_), None) => self.changed(WatchEvent::Unlink(root)),
            (Some(before), Some(now))
                if before != now
                    || (touched && metadata.as_ref().is_some_and(counts_as_change)) =>
            {
                self.changed(WatchEvent::Change(root));
            }
            _ => {}
        }
    }

    /// The system named `path`.
    fn notice(self: &Rc<Self>, path: &str) {
        if path == self.root {
            self.refresh_root(true);
        }
        if !self.dirs.borrow().contains_key(&self.root) {
            return;
        }
        let mut found = Vec::new();
        let mut dir = node::dirname(path);
        while !self.dirs.borrow().contains_key(&dir) && Path::new(&dir).starts_with(&self.root) {
            dir = node::dirname(&dir);
        }
        self.scan(&dir, Some(path), &mut found);
        self.scan(path, None, &mut found);
        self.adopt_all(found);
    }

    /// Reads everything tracked again.
    fn sweep(self: &Rc<Self>) {
        self.refresh_root(false);
        let tracked: Vec<String> = self.dirs.borrow().keys().cloned().collect();
        let mut found = Vec::new();
        for dir in tracked {
            self.scan(&dir, None, &mut found);
        }
        self.adopt_all(found);
    }

    /// The initial scan, one directory to a turn so that a large tree does not hold the thread.
    async fn initial_scan(self: Rc<Self>, mut found: Vec<String>) {
        while let Some(dir) = found.pop() {
            set_immediate().await;
            if self.closed.get() {
                return;
            }
            self.adopt(&dir, &mut found);
        }
        set_immediate().await;
        if self.closed.get() {
            return;
        }
        self.live.set(true);
        self.emit(WatchEvent::Ready);
        drop(start(listen(Rc::downgrade(&self), self.inbox.clone())));
    }
}

/// Applies the system's notices until the watch is closed.
async fn listen(source: Weak<Source>, inbox: SharedInbox) {
    loop {
        let notices = poll_fn(|cx| {
            let mut inbox = inbox.lock().unwrap_or_else(PoisonError::into_inner);
            if inbox.closed {
                Poll::Ready(None)
            } else if inbox.queue.is_empty() {
                inbox.waker = Some(cx.waker().clone());
                Poll::Pending
            } else {
                Poll::Ready(Some(std::mem::take(&mut inbox.queue)))
            }
        })
        .await;
        let (Some(notices), Some(source)) = (notices, source.upgrade()) else {
            return;
        };
        for notice in notices {
            match notice {
                Ok(event) => {
                    if event.need_rescan() {
                        source.sweep();
                    }
                    if matches!(event.kind, EventKind::Access(_)) {
                        continue;
                    }
                    for path in event.paths {
                        source.notice(&path.to_string_lossy());
                    }
                }
                Err(error) => source.failed(&error, &source.root),
            }
        }
    }
}

struct Handle(Rc<Source>);

impl WatchHandle for Handle {
    fn close(&self) -> Task<()> {
        let source = &self.0;
        source.closed.set(true);
        if let Some(ticker) = source.ticker.borrow_mut().take() {
            ticker.clear();
        }
        let watcher = source.watcher.borrow_mut().take();
        drop(watcher);
        deliver(&source.inbox, None);
        source.dirs.borrow_mut().clear();
        let done = Task::pending();
        done.settle(());
        done
    }

    fn watched(&self) -> Vec<(String, Vec<String>)> {
        self.0
            .dirs
            .borrow()
            .iter()
            .map(|(dir, entries)| (dir.clone(), entries.keys().cloned().collect()))
            .collect()
    }
}

/// The root as the system will name it, when that differs from how it was given.
fn resolved_name(root: &str) -> Option<(String, String)> {
    let real = node::realpath(root).ok()?;
    let given = node::resolve(&[&node::cwd(), root]);
    (real != given).then_some((real, given))
}

impl WatchBackend for NativeBackend {
    fn watch(&self, root: &str, options: WatchOptions, sink: EventSink) -> Rc<dyn WatchHandle> {
        let (polling, interval) = polling_override(&options);
        let root = node::resolve(&[&node::cwd(), root]);
        let inbox = SharedInbox::default();
        let source = Rc::new(Source {
            root: root.clone(),
            ignored: options.ignored,
            sink,
            scratch_ignored: !polling,
            refusal: self.refusal(),
            watcher: RefCell::new(None),
            inbox: inbox.clone(),
            dirs: RefCell::default(),
            single: RefCell::new(None),
            live: Cell::new(false),
            closed: Cell::new(false),
            ticker: RefCell::new(None),
        });
        let begin = source.clone();
        drop(start(async move {
            set_immediate().await;
            if begin.closed.get() {
                return;
            }
            let is_dir = std::fs::symlink_metadata(&begin.root).is_ok_and(|m| m.is_dir());
            if !polling {
                let inbox = begin.inbox.clone();
                let renamed = resolved_name(&begin.root);
                let made = notify::recommended_watcher(move |notice: notify::Result<Event>| {
                    let notice = notice.map(|mut event| {
                        if let Some((real, given)) = &renamed {
                            for path in &mut event.paths {
                                if let Ok(rest) = path.strip_prefix(real) {
                                    *path = if rest.as_os_str().is_empty() {
                                        given.into()
                                    } else {
                                        Path::new(given).join(rest)
                                    };
                                }
                            }
                        }
                        event
                    });
                    deliver(&inbox, Some(notice));
                });
                match made {
                    Ok(watcher) => *begin.watcher.borrow_mut() = Some(watcher),
                    Err(error) => begin.failed(&error, &begin.root),
                }
                if !is_dir {
                    // A file, or nothing yet: its directory is what can be watched.
                    begin.watch(&node::dirname(&begin.root), RecursiveMode::NonRecursive);
                } else if RECURSIVE {
                    begin.watch(&begin.root, RecursiveMode::Recursive);
                }
            } else {
                let weak = Rc::downgrade(&begin);
                let every = interval.unwrap_or(DEFAULT_POLL_MS);
                *begin.ticker.borrow_mut() = Some(set_interval(every, move || {
                    if let Some(source) = weak.upgrade()
                        && source.live.get()
                    {
                        source.sweep();
                    }
                }));
            }
            let mut found = Vec::new();
            if is_dir && !begin.skipped(&begin.root, Some(false)) {
                found.push(begin.root.clone());
            } else if !is_dir {
                begin.refresh_root(false);
            }
            begin.initial_scan(found).await;
        }));
        Rc::new(Handle(source))
    }
}
