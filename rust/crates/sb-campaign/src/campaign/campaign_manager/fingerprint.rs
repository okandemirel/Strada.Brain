//! `projectFingerprint`: what the tree IS, for a project that has no repository to say so.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, Metadata};
use std::io::Read as _;

use sb_js::DepthGuard;
use sb_js::path::join;
use sb_log::node_fs;
use sb_rt::date_now;
use sha2::{Digest as _, Sha256};

use super::CampaignManager;
use super::manager::FingerprintEntry;
use super::player_verification::{
    FINGERPRINT_MAX_DIRS, FINGERPRINT_MAX_FILES, FINGERPRINT_SKIP_ANYWHERE,
    FINGERPRINT_SKIP_AT_ROOT,
};

/// Wider than FAT's two-second tick, with room for a clock a little ahead.
const SETTLED_NS: i128 = 5_000_000_000;
/// Far deeper than a path the system accepts.
const MAX_DEPTH: usize = 4096;
const CHUNK: usize = 1024 * 1024;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Size and the two nanosecond stamps, as `statSync(at, { bigint: true })` gives them.
fn stamps(st: &Metadata, at: &str) -> (u64, i128, i128) {
    // What was just read by path cannot be refused but where it went away meanwhile.
    let (mtime, ctime) = node_fs::times_ns(st, at).unwrap_or_default();
    #[cfg(test)]
    let (mtime, ctime) = {
        let pinned = PINNED_STAMPS.get();
        (pinned.0.unwrap_or(mtime), pinned.1.unwrap_or(ctime))
    };
    (st.len(), mtime, ctime)
}

#[cfg(test)]
thread_local! {
    /// The `mtime` and `ctime` every file reports while set: a clock that has not ticked.
    pub(super) static PINNED_STAMPS: std::cell::Cell<(Option<i128>, Option<i128>)> = const {
        std::cell::Cell::new((None, None))
    };
    /// How many files the walks opened to read.
    pub(super) static OPENED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct Walk<'a> {
    known: &'a HashMap<String, FingerprintEntry>,
    remembered: HashMap<String, FingerprintEntry>,
    chunk: Vec<u8>,
    hash: Sha256,
    files: usize,
    dirs: usize,
    incomplete: bool,
    visited: HashSet<(u64, u64)>,
    started_ns: i128,
}

impl Walk<'_> {
    fn walk(&mut self, at: &str, rel: &str, depth: &mut DepthGuard) {
        let Ok(dir) = fs::metadata(at) else {
            self.incomplete = true;
            return;
        };
        // Each directory ONCE, by identity.
        if !self
            .visited
            .insert(node_fs::identity(&dir, at).unwrap_or_default())
        {
            return;
        }
        self.dirs += 1;
        if self.dirs > FINGERPRINT_MAX_DIRS {
            self.incomplete = true;
            return;
        }
        let Some(entries) = names(at) else {
            self.incomplete = true;
            return;
        };
        for entry in entries {
            if FINGERPRINT_SKIP_ANYWHERE.contains(&entry.as_str()) {
                continue;
            }
            if rel.is_empty() && FINGERPRINT_SKIP_AT_ROOT.contains(&entry.as_str()) {
                continue;
            }
            let child = join(&[at, &entry]);
            // A LINK IS CONTENT TOO: its path and target enter the hash before the directory it
            // points at is deduplicated.
            let Ok(link) = fs::symlink_metadata(&child) else {
                self.incomplete = true;
                return;
            };
            if link.file_type().is_symlink() {
                let Ok(target) = fs::read_link(&child) else {
                    self.incomplete = true;
                    return;
                };
                feed(
                    &mut self.hash,
                    format!("{rel}/{entry}:link:{}\n", target.to_string_lossy()),
                );
            }
            let Ok(st) = fs::metadata(&child) else {
                self.incomplete = true;
                return;
            };
            if st.is_dir() {
                let below = format!("{rel}/{entry}");
                if depth.enter(|d| self.walk(&child, &below, d)).is_err() {
                    self.incomplete = true;
                }
                if self.incomplete {
                    return;
                }
                continue;
            }
            self.files += 1;
            if self.files > FINGERPRINT_MAX_FILES {
                self.incomplete = true;
                return;
            }
            self.file(&child, format!("{rel}/{entry}"), &st);
            if self.incomplete {
                return;
            }
        }
    }

    fn file(&mut self, child: &str, key: String, st: &Metadata) {
        let (size, mtime_ns, ctime_ns) = stamps(st, child);
        // The later of the two: a copy that preserved an old mtime changed the file at its ctime.
        let changed_ns = mtime_ns.max(ctime_ns);
        let settled = changed_ns <= self.started_ns - SETTLED_NS;
        let read = self
            .known
            .get(&key)
            .filter(|k| k.size == size && k.mtime_ns == mtime_ns && k.ctime_ns == ctime_ns);
        // Only a regular file has bytes to read: opening a FIFO blocks until a writer comes.
        if (settled && read.is_none()) || !st.is_file() {
            feed(
                &mut self.hash,
                format!("{key}:{size}:{mtime_ns}:{ctime_ns}\n"),
            );
            return;
        }
        let known = read
            .filter(|r| settled && r.settled)
            .map(|r| r.digest.clone());
        let digest = match known {
            Some(digest) => digest,
            None => match self.digest(child) {
                Some(digest) => digest,
                None => {
                    self.incomplete = true;
                    return;
                }
            },
        };
        feed(
            &mut self.hash,
            format!("{key}:{size}:{mtime_ns}:{ctime_ns}:bytes={digest}\n"),
        );
        self.remembered.insert(
            key,
            FingerprintEntry {
                size,
                mtime_ns,
                ctime_ns,
                digest,
                settled,
            },
        );
    }

    fn digest(&mut self, at: &str) -> Option<String> {
        #[cfg(test)]
        OPENED.set(OPENED.get() + 1);
        let mut file = File::open(at).ok()?;
        self.chunk.resize(CHUNK, 0);
        let mut bytes = Sha256::new();
        loop {
            match file.read(&mut self.chunk) {
                Ok(0) => break,
                Ok(n) => bytes.update(self.chunk.get(..n)?),
                Err(_) => return None,
            }
        }
        Some(hex(&bytes.finalize()))
    }
}

#[cfg(test)]
thread_local! {
    /// The strings the walks hashed, kept for the tests: the stamps in them are the machine's.
    pub(super) static HASHED: std::cell::RefCell<Vec<String>> = const {
        std::cell::RefCell::new(Vec::new())
    };
}

/// `hash.update(line)`.
fn feed(hash: &mut Sha256, line: String) {
    #[cfg(test)]
    HASHED.with(|lines| lines.borrow_mut().push(line.clone()));
    hash.update(line);
}

/// `readdirSync(at).sort()`.
fn names(at: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(at).ok()? {
        out.push(entry.ok()?.file_name().to_string_lossy().into_owned());
    }
    out.sort_by(|a, b| sb_js::cmp16(a, b));
    Some(out)
}

impl CampaignManager {
    /// Every file's path, size, mtime and ctime under the project, less what a build or a run
    /// writes at its root. "" for a walk that could not finish. The "fp:" prefix keeps it apart
    /// from a git revision.
    pub(crate) fn project_fingerprint(&self) -> String {
        let known = self.fingerprint_bytes.borrow();
        let mut walk = Walk {
            known: &known,
            remembered: HashMap::new(),
            chunk: Vec::new(),
            hash: Sha256::new(),
            files: 0,
            dirs: 0,
            incomplete: false,
            visited: HashSet::new(),
            started_ns: date_now() as i128 * 1_000_000,
        };
        walk.walk(&self.project_root, "", &mut DepthGuard::new(MAX_DEPTH));
        let Walk {
            remembered,
            hash,
            incomplete,
            ..
        } = walk;
        drop(known);
        if incomplete {
            return String::new();
        }
        // Only a finished walk saw every file; an unfinished one keeps what was known.
        *self.fingerprint_bytes.borrow_mut() = remembered;
        format!("fp:{}", hex(&hash.finalize()))
    }
}
