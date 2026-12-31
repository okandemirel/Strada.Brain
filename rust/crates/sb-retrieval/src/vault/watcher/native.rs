//! The event source the product uses: `chokidar` as the watcher sees it. The operating system
//! says where something happened; what happened is read off the tracked tree, so the events are
//! the same however the system groups or repeats its notices.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::future::poll_fn;
use std::path::Path;
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Poll, Waker};

#[cfg(not(target_os = "macos"))]
use notify::Watcher;
use notify::{Event, EventKind, RecursiveMode};
use sb_rt::{Task, set_immediate, set_interval, start};

use super::super::node;
use super::gate::Gate;
use super::{EventSink, Ignored, WatchBackend, WatchEvent, WatchHandle, WatchOptions};

/// `fs.watchFile`'s interval when none is given.
const DEFAULT_POLL_MS: f64 = 5007.0;
/// macOS watches each file beside its directory, and a notice names the watched object itself.
/// Elsewhere the watch of a directory names what happened in it.
const PER_FILE: bool = cfg!(target_os = "macos");

#[cfg(target_os = "macos")]
type SystemWatcher = super::kqueue::KqueueWatcher;
#[cfg(not(target_os = "macos"))]
type SystemWatcher = notify::RecommendedWatcher;

#[cfg(target_os = "macos")]
fn system_watcher(
    handler: impl Fn(notify::Result<Event>) + Send + 'static,
) -> notify::Result<SystemWatcher> {
    SystemWatcher::new(handler)
}

#[cfg(not(target_os = "macos"))]
fn system_watcher(
    handler: impl Fn(notify::Result<Event>) + Send + 'static,
) -> notify::Result<SystemWatcher> {
    notify::recommended_watcher(handler)
}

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

/// What a file looked like when it was last read. All zero when it is not there.
#[derive(Clone, Copy, Default, PartialEq)]
struct Stamp {
    mtime: f64,
    size: u64,
    inode: u64,
}

/// A name keeps its kind for as long as every reading finds it, whatever takes its place.
#[derive(Clone, PartialEq)]
enum Entry {
    /// `link` is the target the name last had as a link.
    File {
        stamp: Stamp,
        link: Option<String>,
    },
    Link {
        target: String,
    },
    Dir,
}

/// `stats.ino`: the inode, on Windows the file's index; 0 when it cannot be asked.
fn inode(metadata: &std::fs::Metadata, path: &str) -> u64 {
    sb_log::node_fs::identity(metadata, path).map_or(0, |(_, ino)| ino)
}

#[cfg(unix)]
fn readable(metadata: &std::fs::Metadata) -> bool {
    std::os::unix::fs::PermissionsExt::mode(&metadata.permissions()) & 0o400 != 0
}

#[cfg(not(unix))]
fn readable(_: &std::fs::Metadata) -> bool {
    true
}

#[cfg(unix)]
fn atime_ms(metadata: &std::fs::Metadata) -> f64 {
    use std::os::unix::fs::MetadataExt;
    metadata.atime() as f64 * 1e3 + metadata.atime_nsec() as f64 / 1e6
}

#[cfg(not(unix))]
fn atime_ms(metadata: &std::fs::Metadata) -> f64 {
    metadata
        .accessed()
        .ok()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0.0, |at| at.as_secs_f64() * 1e3)
}

/// `chokidar`'s test that not only the time of access changed.
fn counts_as_change(before: Stamp, metadata: &std::fs::Metadata) -> bool {
    let (accessed, modified) = (atime_ms(metadata), node::mtime_ms(metadata));
    accessed == 0.0 || accessed <= modified || modified != before.mtime
}

/// `setFsWatchFileListener`'s test when polling.
fn poll_reports(before: Stamp, now: Stamp) -> bool {
    before != now && (now.size != before.size || now.mtime > before.mtime || now.mtime == 0.0)
}

fn stamp(metadata: &std::fs::Metadata, path: &str) -> Stamp {
    Stamp {
        mtime: node::mtime_ms(metadata),
        size: metadata.len(),
        inode: inode(metadata, path),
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
    gate: Rc<Gate>,
    polling: bool,
    refusal: Option<(String, String)>,
    watcher: RefCell<Option<SystemWatcher>>,
    inbox: SharedInbox,
    /// Directory to entries.
    dirs: RefCell<BTreeMap<String, BTreeMap<String, Entry>>>,
    /// The root when it is not a directory.
    single: RefCell<Option<Stamp>>,
    /// The directories whose watch was refused: a change of theirs is not theirs to notice.
    refused: RefCell<HashSet<String>>,
    /// Polling: what each tracked directory looked like.
    polled: RefCell<HashMap<String, Stamp>>,
    /// Polling: the root is no longer looked at.
    lost: Cell<bool>,
    /// The root was there from the start, so its return is not waited for.
    began: Cell<bool>,
    /// The root was a link at the start, so a directory that takes its place is not
    /// read (`chokidar` watches a link through the directory the link is in).
    linked: Cell<bool>,
    live: Cell<bool>,
    ticker: RefCell<Option<sb_rt::TimerHandle>>,
}

impl Source {
    fn emit(&self, event: WatchEvent) {
        self.gate.emit(event);
    }

    /// An `add`, `change` or `unlink`: none during the initial scan.
    fn changed(&self, event: WatchEvent) {
        if self.live.get() {
            self.gate.pass(event);
        }
    }

    fn skipped(&self, path: &str, is_file: Option<bool>) -> bool {
        is_scratch_path(path) || (self.ignored)(path, is_file)
    }

    fn watch(&self, path: &str, mode: RecursiveMode) {
        if let Some((code, message)) = self.refusal.clone() {
            self.refused.borrow_mut().insert(path.to_owned());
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
            self.refused.borrow_mut().insert(path.to_owned());
            self.failed(&error, path);
        }
    }

    fn unwatch(&self, path: &str) {
        if let Some(watcher) = self.watcher.borrow_mut().as_mut() {
            // The system may have dropped the watch of a removed path by itself.
            let _ = watcher.unwatch(Path::new(path));
        }
    }

    /// The watch a file has of its own, on whatever its name leads to now.
    fn watch_file(&self, path: &str) {
        if PER_FILE && !self.polling {
            self.watch(path, RecursiveMode::NonRecursive);
        }
    }

    fn unwatch_file(&self, path: &str) {
        if PER_FILE && !self.polling {
            self.unwatch(path);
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
                #[cfg(target_os = "macos")]
                _ if io.raw_os_error() == Some(libc::EMFILE) => {
                    (Some("EMFILE"), "too many open files".to_owned())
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
    fn forget(&self, dir: &str) {
        let Some(entries) = self.dirs.borrow_mut().remove(dir) else {
            return;
        };
        self.polled.borrow_mut().remove(dir);
        self.refused.borrow_mut().remove(dir);
        self.unwatch(dir);
        for (name, entry) in entries {
            let path = node::join(&[dir, &name]);
            if matches!(entry, Entry::File { .. }) {
                self.unwatch_file(&path);
            }
            match entry {
                Entry::Dir => self.forget(&path),
                _ if self.gate.takes_removal(&path) => self.changed(WatchEvent::Unlink(path)),
                _ => {}
            }
        }
    }

    /// Drops a directory that cannot be read, so that its parent finds it again as a new one.
    fn detach(&self, dir: &str) {
        self.forget(dir);
        if let Some(entries) = self.dirs.borrow_mut().get_mut(&node::dirname(dir)) {
            entries.remove(node::basename(dir));
        }
    }

    /// A tracked file as it is now: `None` when it is gone. Says whether that is a `change`.
    fn look(&self, path: &str, before: Stamp, touched: bool) -> Option<(Stamp, bool)> {
        let metadata = std::fs::metadata(path).ok()?;
        let now = stamp(&metadata, path);
        let differs = if self.polling {
            poll_reports(before, now)
        } else {
            touched || before != now
        };
        Some((now, differs && counts_as_change(before, &metadata)))
    }

    /// Reads one tracked directory again and reports the difference. Directories that are new
    /// are added to `found`. `touched` are the paths the system named.
    fn scan(&self, dir: &str, touched: &[String], found: &mut Vec<String>) {
        let Some(previous) = self.dirs.borrow().get(dir).cloned() else {
            return;
        };
        let listing = match std::fs::read_dir(dir) {
            Ok(listing) => listing,
            Err(error) => {
                if error.kind() != std::io::ErrorKind::PermissionDenied || !previous.is_empty() {
                    self.detach(dir);
                }
                return;
            }
        };
        let mut names: Vec<String> = listing
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort_by(|a, b| sb_js::cmp16(a, b));
        let listed = names.clone();

        let mut current = BTreeMap::new();
        let mut events = Vec::new();
        for name in names {
            let path = node::join(&[dir, &name]);
            let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            let kind = metadata.file_type();
            if self.skipped(&path, Some(metadata.is_file())) {
                continue;
            }
            let target = if kind.is_symlink() {
                node::realpath(&path).ok()
            } else {
                None
            };
            let entry = match previous.get(&name).cloned() {
                None if kind.is_symlink() => {
                    let Some(target) = target else { continue };
                    // Links are reported during the initial scan too.
                    self.gate.pass(WatchEvent::Add(path.clone()));
                    Entry::Link { target }
                }
                None if kind.is_dir() => {
                    found.push(path.clone());
                    Entry::Dir
                }
                None if readable(&metadata) => {
                    events.push(WatchEvent::Add(path.clone()));
                    Entry::File {
                        stamp: stamp(&metadata, &path),
                        link: None,
                    }
                }
                None => continue,
                Some(Entry::Dir) if kind.is_dir() || self.polling => Entry::Dir,
                Some(Entry::Dir) => {
                    let entry = match target {
                        Some(target) => Entry::Link { target },
                        None if readable(&metadata) && !kind.is_symlink() => Entry::File {
                            stamp: stamp(&metadata, &path),
                            link: None,
                        },
                        None => continue,
                    };
                    events.push(WatchEvent::Add(path.clone()));
                    entry
                }
                Some(Entry::Link { target: before }) => {
                    if kind.is_file() && !readable(&metadata) {
                        continue;
                    }
                    let now = target.unwrap_or_else(|| before.clone());
                    if now != before {
                        events.push(WatchEvent::Change(path.clone()));
                    }
                    Entry::Link { target: now }
                }
                Some(Entry::File {
                    stamp: mut last,
                    mut link,
                }) => {
                    if target.is_some() && target != link {
                        link = target;
                        events.push(WatchEvent::Change(path.clone()));
                    }
                    if !self.polling {
                        let Some((now, change)) = self.look(&path, last, touched.contains(&path))
                        else {
                            continue;
                        };
                        last = now;
                        if change {
                            events.push(WatchEvent::Change(path.clone()));
                        }
                    }
                    if kind.is_file() && !readable(&metadata) {
                        continue;
                    }
                    Entry::File { stamp: last, link }
                }
            };
            current.insert(name, entry);
        }
        for (name, entry) in &current {
            if matches!(entry, Entry::File { .. }) {
                self.watch_file(&node::join(&[dir, name]));
            }
        }
        let mut gone_dirs = Vec::new();
        for (name, before) in previous {
            let path = node::join(&[dir, &name]);
            let after = current.get(&name);
            if matches!(before, Entry::File { .. }) && !matches!(after, Some(Entry::File { .. })) {
                self.unwatch_file(&path);
            }
            if before == Entry::Dir && after != Some(&Entry::Dir) {
                gone_dirs.push(path);
            } else if after.is_none() {
                // The listing lacks the name, yet it can still lead to the file: its letter case
                // changed. The file's own watch then reports a change. The notice of the folder
                // can arrive first and end that watch, so the change is reported here.
                if PER_FILE
                    && !self.polling
                    && !listed.contains(&name)
                    && let Entry::File { stamp: last, .. } = &before
                    && std::fs::metadata(&path).is_ok_and(|m| stamp(&m, &path).inode == last.inode)
                {
                    events.push(WatchEvent::Change(path.clone()));
                }
                if self.gate.takes_removal(&path) {
                    events.push(WatchEvent::Unlink(path));
                } else {
                    current.insert(name, before);
                }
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
    fn adopt(&self, dir: &str, found: &mut Vec<String>) {
        self.dirs
            .borrow_mut()
            .insert(dir.to_owned(), BTreeMap::new());
        if self.polling {
            let now = std::fs::metadata(dir).map_or(Stamp::default(), |m| stamp(&m, dir));
            self.polled.borrow_mut().insert(dir.to_owned(), now);
        } else {
            self.watch(dir, RecursiveMode::NonRecursive);
        }
        self.scan(dir, &[], found);
    }

    fn adopt_all(&self, mut found: Vec<String>) {
        while let Some(dir) = found.pop() {
            self.adopt(&dir, &mut found);
        }
    }

    /// Looks at the root itself, which may appear, go or change its kind.
    fn refresh_root(&self, touched: bool) {
        let metadata = std::fs::symlink_metadata(&self.root).ok();
        let is_dir = metadata.as_ref().is_some_and(|m| m.is_dir());
        if is_dir && !self.linked.get() {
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
        } else if !is_dir && !self.polling {
            self.forget(&self.root);
        }
        let now = metadata
            .as_ref()
            .filter(|m| !m.is_dir() && !self.skipped(&self.root, Some(m.is_file())))
            .map(|m| stamp(m, &self.root));
        let before = self.single.replace(now);
        let root = self.root.clone();
        match now {
            Some(_) => self.watch_file(&root),
            None if before.is_some() => self.unwatch_file(&root),
            None => {}
        }
        match (before, now) {
            (None, Some(_)) => self.changed(WatchEvent::Add(root)),
            (Some(before), None) => {
                if self.gate.takes_removal(&root) {
                    self.changed(WatchEvent::Unlink(root));
                } else {
                    self.single.replace(Some(before));
                }
            }
            (Some(before), Some(now)) => {
                let differs = if self.polling {
                    poll_reports(before, now)
                } else {
                    touched || before != now
                };
                if differs && metadata.is_some_and(|m| counts_as_change(before, &m)) {
                    self.changed(WatchEvent::Change(root));
                }
            }
            (None, None) => {}
        }
    }

    /// A notice of a watched file that is still the one last read: only the file is looked at,
    /// and its directory is not read again. Says whether this was such a notice.
    fn file_notice(&self, path: &str) -> bool {
        let (dir, name) = (node::dirname(path), node::basename(path));
        let Some(Entry::File { stamp: before, .. }) = self
            .dirs
            .borrow()
            .get(&dir)
            .and_then(|entries| entries.get(name))
            .cloned()
        else {
            return false;
        };
        let Some((now, change)) = self
            .look(path, before, true)
            .filter(|(now, _)| now.inode == before.inode)
        else {
            return false;
        };
        if let Some(Entry::File { stamp, .. }) = self
            .dirs
            .borrow_mut()
            .get_mut(&dir)
            .and_then(|entries| entries.get_mut(name))
        {
            *stamp = now;
        }
        if change {
            self.changed(WatchEvent::Change(path.to_owned()));
        }
        true
    }

    /// The system named these paths.
    fn notice(&self, paths: &[String]) {
        if paths.contains(&self.root) {
            self.refresh_root(true);
        } else if PER_FILE && paths.contains(&node::dirname(&self.root)) {
            // The watch of the folder of a root that is a file.
            self.refresh_root(false);
        }
        if !self.dirs.borrow().contains_key(&self.root) {
            return;
        }
        // Each directory once, in the order of its last notice.
        let mut jobs: Vec<(String, Vec<String>)> = Vec::new();
        let mut again = |dir: String, touched: Option<&String>| {
            let at = jobs.iter().position(|(known, _)| *known == dir);
            let mut job = at.map_or_else(|| (dir, Vec::new()), |at| jobs.remove(at));
            job.1.extend(touched.cloned());
            jobs.push(job);
        };
        for path in paths {
            if PER_FILE {
                if self.dirs.borrow().contains_key(path)
                    && !self.refused.borrow().contains(path)
                    && Path::new(path).is_dir()
                {
                    again(path.clone(), None);
                    continue;
                }
                if self.file_notice(path) {
                    continue;
                }
            }
            let mut dir = node::dirname(path);
            while !self.dirs.borrow().contains_key(&dir) && Path::new(&dir).starts_with(&self.root)
            {
                dir = node::dirname(&dir);
            }
            again(dir, Some(path));
            if self.dirs.borrow().contains_key(path) && !self.refused.borrow().contains(path) {
                again(path.clone(), None);
            }
        }
        let mut found = Vec::new();
        for (dir, touched) in jobs {
            self.scan(&dir, &touched, &mut found);
        }
        self.adopt_all(found);
    }

    /// Reads everything tracked again.
    fn sweep(&self) {
        self.refresh_root(false);
        let tracked: Vec<String> = self.dirs.borrow().keys().cloned().collect();
        let mut found = Vec::new();
        for dir in tracked {
            self.scan(&dir, &[], &mut found);
        }
        self.adopt_all(found);
    }

    /// One round of polling. A directory is read again only when it changed itself, and each
    /// file that was tracked before that reading is looked at on its own.
    fn poll(&self) {
        if self.lost.get() {
            return;
        }
        self.refresh_root(false);
        let tracked: Vec<String> = self.dirs.borrow().keys().cloned().collect();
        let mut found = Vec::new();
        for dir in tracked {
            let Some(entries) = self.dirs.borrow().get(&dir).cloned() else {
                continue;
            };
            let now = std::fs::metadata(&dir).map_or(Stamp::default(), |m| stamp(&m, &dir));
            let before = self
                .polled
                .borrow_mut()
                .insert(dir.clone(), now)
                .unwrap_or_default();
            if poll_reports(before, now) && now.mtime != 0.0 {
                self.scan(&dir, &[], &mut found);
            }
            for (name, entry) in entries {
                if let Entry::File { stamp, .. } = entry {
                    self.poll_file(&dir, &name, stamp);
                }
            }
        }
        self.adopt_all(found);
    }

    fn poll_file(&self, dir: &str, name: &str, before: Stamp) {
        let path = node::join(&[dir, name]);
        let looked = self.look(&path, before, false);
        {
            let mut dirs = self.dirs.borrow_mut();
            let Some(Entry::File { stamp, .. }) =
                dirs.get_mut(dir).and_then(|entries| entries.get_mut(name))
            else {
                return;
            };
            *stamp = looked.map_or(Stamp::default(), |(now, _)| now);
        }
        match looked {
            Some((_, true)) => self.changed(WatchEvent::Change(path)),
            None if before != Stamp::default() && self.gate.takes_removal(&path) => {
                if let Some(entries) = self.dirs.borrow_mut().get_mut(dir) {
                    entries.remove(name);
                }
                self.changed(WatchEvent::Unlink(path));
                self.emptied(dir);
            }
            _ => {}
        }
    }

    /// A directory whose last entry went is dropped when it cannot be read, and so on upwards.
    fn emptied(&self, dir: &str) {
        let mut dir = dir.to_owned();
        while self.dirs.borrow().get(&dir).is_some_and(BTreeMap::is_empty)
            && std::fs::read_dir(&dir).is_err()
        {
            self.detach(&dir);
            if dir == self.root {
                self.lost.set(self.began.get());
                return;
            }
            dir = node::dirname(&dir);
        }
    }

    /// The initial scan, one directory to a turn so that a large tree does not hold the thread.
    async fn initial_scan(self: Rc<Self>, mut found: Vec<String>) {
        while let Some(dir) = found.pop() {
            set_immediate().await;
            if self.gate.is_closed() {
                return;
            }
            self.adopt(&dir, &mut found);
        }
        set_immediate().await;
        if self.gate.is_closed() {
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
        let mut paths = Vec::new();
        for notice in notices {
            match notice {
                Ok(event) => {
                    if event.need_rescan() {
                        source.sweep();
                    }
                    if !matches!(event.kind, EventKind::Access(_)) {
                        let named = event.paths.iter();
                        paths.extend(named.map(|path| path.to_string_lossy().into_owned()));
                    }
                }
                Err(error) => source.failed(&error, &source.root),
            }
        }
        source.notice(&paths);
    }
}

struct Handle(Rc<Source>);

impl WatchHandle for Handle {
    fn close(&self) -> Task<()> {
        let source = &self.0;
        source.gate.close();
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

impl WatchBackend for NativeBackend {
    fn watch(&self, root: &str, options: WatchOptions, sink: EventSink) -> Rc<dyn WatchHandle> {
        let (polling, interval) = polling_override(&options);
        let root = node::resolve(&[&node::cwd(), root]);
        let inbox = SharedInbox::default();
        let source = Rc::new(Source {
            root: root.clone(),
            ignored: options.ignored,
            gate: Gate::new(sink),
            polling,
            refusal: self.refusal(),
            watcher: RefCell::new(None),
            inbox: inbox.clone(),
            dirs: RefCell::default(),
            single: RefCell::new(None),
            refused: RefCell::default(),
            polled: RefCell::default(),
            lost: Cell::new(false),
            began: Cell::new(false),
            linked: Cell::new(false),
            live: Cell::new(false),
            ticker: RefCell::new(None),
        });
        let begin = source.clone();
        drop(start(async move {
            set_immediate().await;
            if begin.gate.is_closed() {
                return;
            }
            let is_dir = std::fs::symlink_metadata(&begin.root).is_ok_and(|m| m.is_dir());
            begin.began.set(is_dir);
            begin
                .linked
                .set(std::fs::symlink_metadata(&begin.root).is_ok_and(|m| m.is_symlink()));
            if !polling {
                let inbox = begin.inbox.clone();
                let made = system_watcher(move |notice| deliver(&inbox, Some(notice)));
                match made {
                    Ok(watcher) => *begin.watcher.borrow_mut() = Some(watcher),
                    Err(error) => begin.failed(&error, &begin.root),
                }
                if !is_dir {
                    // A file, or nothing yet: its directory is what can be watched.
                    begin.watch(&node::dirname(&begin.root), RecursiveMode::NonRecursive);
                }
            } else {
                let weak = Rc::downgrade(&begin);
                let every = interval.unwrap_or(DEFAULT_POLL_MS);
                *begin.ticker.borrow_mut() = Some(set_interval(every, move || {
                    if let Some(source) = weak.upgrade()
                        && source.live.get()
                    {
                        source.poll();
                    }
                }));
                // A root whose folder is missing as well is not waited for.
                if !is_dir && std::fs::metadata(node::dirname(&begin.root)).is_err() {
                    begin.lost.set(true);
                }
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
