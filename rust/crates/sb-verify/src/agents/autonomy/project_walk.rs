//! `agents/autonomy/project-walk.ts`: one asynchronous walk of a project directory, replayed by
//! the synchronous checks. Its stack walk is also the walk of those checks themselves.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use sb_js::dir::{DirEntry, Kind, read_dir_sorted};

use crate::text::{join, read_utf8};

/// How an entry resolves: a symlink is recorded with what it points at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Dir,
    File,
    LinkDir,
    LinkFile,
    LinkBroken,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeEntry {
    pub name: String,
    pub kind: EntryKind,
}

#[derive(Clone, Copy, Debug)]
pub struct ReplayOptions {
    /// How many MATCHING files the walk may return.
    pub budget: usize,
    /// How many directory entries the walk may visit.
    pub visit_cap: usize,
    /// true: the readdir + statSync walkers, where symlinks are followed and an entry stat
    /// cannot resolve is skipped. false: the Dirent walkers, where a symlink is a file.
    pub follow_links: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReplayResult {
    pub files: Vec<String>,
    /// Directories were left unread (budget or visit cap).
    pub truncated: bool,
    /// The walk stopped on the visit cap with directories still unread.
    pub visit_cap_hit: bool,
}

/// What a walk asks of a file path.
pub type Matcher<'a> = dyn Fn(&str) -> bool + 'a;

fn link_target(full: &str) -> EntryKind {
    match std::fs::metadata(full) {
        Ok(target) if target.is_dir() => EntryKind::LinkDir,
        Ok(_) => EntryKind::LinkFile,
        Err(_) => EntryKind::LinkBroken,
    }
}

fn entry(dir: &str, dirent: DirEntry) -> TreeEntry {
    let kind = match dirent.kind {
        Kind::Directory => EntryKind::Dir,
        Kind::Symlink => link_target(&join(&[dir, &dirent.name])),
        Kind::File | Kind::Other => EntryKind::File,
    };
    TreeEntry {
        name: dirent.name,
        kind,
    }
}

fn read_entries_sync(dir: &str) -> Option<Vec<TreeEntry>> {
    let dirents = read_dir_sorted(dir).ok()?;
    Some(dirents.into_iter().map(|d| entry(dir, d)).collect())
}

/// `readdirSync(dir)` and a `statSync` of every name, as the `followLinks` walkers read a
/// directory: a name `stat` cannot resolve is one the walk skips, link or not.
fn read_stated(dir: &str) -> Option<Vec<TreeEntry>> {
    let dirents = read_dir_sorted(dir).ok()?;
    Some(
        dirents
            .into_iter()
            .map(|d| {
                let kind = link_target(&join(&[dir, &d.name]));
                TreeEntry { name: d.name, kind }
            })
            .collect(),
    )
}

/// The stack walk itself.
fn stack_walk(
    dir: &str,
    matches: Option<&Matcher<'_>>,
    opts: ReplayOptions,
    mut read: impl FnMut(&str) -> Option<Vec<TreeEntry>>,
) -> ReplayResult {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_owned()];
    let mut visited = 0;
    while out.len() < opts.budget && visited < opts.visit_cap {
        let Some(current) = stack.pop() else { break };
        let Some(entries) = read(&current) else {
            continue;
        };
        for entry in entries {
            visited += 1;
            let full = join(&[&current, &entry.name]);
            if opts.follow_links && entry.kind == EntryKind::LinkBroken {
                continue;
            }
            let is_dir = entry.kind == EntryKind::Dir
                || (opts.follow_links && entry.kind == EntryKind::LinkDir);
            if is_dir {
                stack.push(full);
            } else if matches.is_none_or(|m| m(&full)) {
                out.push(full);
            }
        }
    }
    ReplayResult {
        files: out,
        truncated: !stack.is_empty(),
        visit_cap_hit: !stack.is_empty() && visited >= opts.visit_cap,
    }
}

/// The walk of the synchronous checks that follow links: `readdirSync` and `statSync`.
pub(crate) fn walk_following(
    dir: &str,
    matches: Option<&Matcher<'_>>,
    budget: usize,
    visit_cap: usize,
) -> ReplayResult {
    let opts = ReplayOptions {
        budget,
        visit_cap,
        follow_links: true,
    };
    stack_walk(dir, matches, opts, read_stated)
}

#[derive(Clone, Debug, Default)]
pub struct TreeSnapshot {
    pub root: String,
    dirs: HashMap<String, Option<Vec<TreeEntry>>>,
}

impl TreeSnapshot {
    pub fn new(root: String, dirs: HashMap<String, Option<Vec<TreeEntry>>>) -> Self {
        Self { root, dirs }
    }

    /// The synchronous stack walk, over the recorded directories.
    pub fn replay(
        &self,
        dir: &str,
        matches: Option<&Matcher<'_>>,
        opts: ReplayOptions,
    ) -> ReplayResult {
        stack_walk(dir, matches, opts, |current| match self.dirs.get(current) {
            Some(recorded) => recorded.clone(),
            None => read_entries_sync(current),
        })
    }
}

/// `readEntries(dir)`: one `await` of the readdir, and one of the `stat` of each link.
/// An `fs/promises` call of the asynchronous measurement: the work happens at the call, and the
/// loop takes a turn before the answer arrives, so timers and other chains are served meanwhile.
pub(crate) async fn io<T>(done: T) -> T {
    sb_rt::set_immediate().await;
    done
}

async fn read_entries(dir: &str) -> Option<Vec<TreeEntry>> {
    let dirents = io(read_dir_sorted(dir)).await.ok()?;
    let mut out = Vec::new();
    for d in dirents {
        if d.kind != Kind::Symlink {
            out.push(entry(dir, d));
            continue;
        }
        let kind = io(link_target(&join(&[dir, &d.name]))).await;
        out.push(TreeEntry { name: d.name, kind });
    }
    Some(out)
}

/// Record `root` in the order the synchronous walkers visit it, until `visit_cap` entries were
/// seen.
pub async fn snapshot_tree(root: String, visit_cap: usize) -> TreeSnapshot {
    let mut dirs = HashMap::new();
    let mut stack = vec![root.clone()];
    let mut visited = 0;
    while visited < visit_cap {
        let Some(current) = stack.pop() else { break };
        let entries = sb_rt::start({
            let current = current.clone();
            async move { read_entries(&current).await }
        })
        .await;
        if let Some(entries) = &entries {
            for entry in entries {
                visited += 1;
                if matches!(entry.kind, EntryKind::Dir | EntryKind::LinkDir) {
                    stack.push(join(&[&current, &entry.name]));
                }
            }
        }
        dirs.insert(current, entries);
    }
    TreeSnapshot { root, dirs }
}

/// How many files [`for_each_file_text`] reads at once by default.
pub const READ_CONCURRENCY: usize = 16;

/// Read many files, a few at a time, handing each one's text to `use_text` as it arrives. An
/// unreadable file is passed as `None`.
pub async fn for_each_file_text(
    files: Vec<String>,
    use_text: impl FnMut(&str, Option<String>) + 'static,
    concurrency: usize,
) {
    let files = Rc::new(files);
    let next = Rc::new(RefCell::new(0_usize));
    let use_text = Rc::new(RefCell::new(use_text));
    let workers = concurrency.min(files.len());
    let started = (0..workers)
        .map(|_| {
            let (files, next, use_text) = (files.clone(), next.clone(), use_text.clone());
            sb_rt::start(async move {
                loop {
                    let index = {
                        let mut next = next.borrow_mut();
                        let index = *next;
                        if index >= files.len() {
                            break;
                        }
                        *next += 1;
                        index
                    };
                    let Some(file) = files.get(index) else { break };
                    let text = io(read_utf8(file)).await.ok();
                    (use_text.borrow_mut())(file, text);
                }
            })
        })
        .collect();
    sb_rt::all(started).await;
}

/// `readFileSync`, answered from `cache` when the text was read ahead.
pub fn cached_read_file(
    cache: Option<&HashMap<String, String>>,
    file: &str,
) -> std::io::Result<String> {
    match cache.and_then(|c| c.get(file)) {
        Some(hit) => Ok(hit.clone()),
        None => read_utf8(file),
    }
}
