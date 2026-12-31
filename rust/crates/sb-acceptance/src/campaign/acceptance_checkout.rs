//! `campaign/acceptance-checkout.ts`: the campaign's acceptance checks in the checkout.
//!
//! Every write of the checks reaches the shared code index through its one point
//! (`lease_code_index::index_changed_files`), after the write and after any project write lock is
//! let go; [`AcceptanceFolderWrites`] names the files.

use sb_codeintel::intelligence::framework::terminate;
use std::collections::HashSet;
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use sb_log::get_logger_safe;
use sb_log::logger::Meta;
use sb_rt::start;
use sb_workspace::agents::multi::lease_code_index::{
    ACCEPTANCE_CHECKS, INDEX_WAIT_MS, checkout_code_index, index_changed_files,
};

use crate::campaign::acceptance_files::{
    AcceptanceHarness, AcceptanceMaterializeMode, resolve_root, restore_acceptance,
};
use crate::campaign::scope_types::{ACCEPTANCE_DIR, AcceptanceSource};

/// Every file under the acceptance folder now, and the folder's meta, project-relative.
fn acceptance_folder_files(project_root: &str) -> Vec<String> {
    let root = resolve_root(project_root);
    let mut out = Vec::new();
    let meta = format!("{ACCEPTANCE_DIR}.meta");
    if Path::new(&sb_js::path::join(&[&root, &meta])).exists() {
        out.push(meta);
    }
    walk(&root, ACCEPTANCE_DIR, 0, &mut out);
    out
}

/// Deeper than any path the system accepts.
const MAX_DEPTH: usize = 4096;

fn walk(root: &str, rel: &str, depth: usize, out: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(sb_js::path::join(&[root, rel])) else {
        return;
    };
    let Ok(mut entries) = entries.collect::<Result<Vec<_>, _>>() else {
        return;
    };
    // `readdirSync` sorts by bytes.
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let name = format!("{rel}/{}", entry.file_name().to_string_lossy());
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            if depth < MAX_DEPTH {
                walk(root, &name, depth + 1, out);
            }
        } else {
            out.push(name);
        }
    }
}

/// The files the acceptance folder held before or after each write, for the code index. What is on
/// disk when the index updates decides; a file named but unchanged costs a hash compare.
pub struct AcceptanceFolderWrites {
    project_root: String,
    /// In the order first noted.
    files: Vec<String>,
    seen: HashSet<String>,
}

impl AcceptanceFolderWrites {
    pub fn new(project_root: impl Into<String>) -> Self {
        Self {
            project_root: project_root.into(),
            files: Vec::new(),
            seen: HashSet::new(),
        }
    }

    /// Run `write`, noting the folder's files before and after it, whether it fails or not.
    pub fn around<T>(&mut self, write: impl FnOnce() -> T) -> T {
        self.note();
        let done = write();
        self.note();
        done
    }

    /// Every file noted since the last take.
    pub fn take(&mut self) -> Vec<String> {
        self.seen.clear();
        std::mem::take(&mut self.files)
    }

    fn note(&mut self) {
        for rel in acceptance_folder_files(&self.project_root) {
            if self.seen.insert(rel.clone()) {
                self.files.push(rel);
            }
        }
    }
}

/// `execFileSync("git", ...)`'s `maxBuffer`.
const MAX_BUFFER: usize = 1024 * 1024;

/// `execFileSync("git", ["-C", root, "ls-files", "--", ACCEPTANCE_DIR], { timeout: 20_000 })`:
/// its output, or nothing where the call would throw. What git writes to stderr is passed on
/// once it has ended, and counts against `maxBuffer` too.
fn committed_files(project_root: &str) -> Option<Vec<u8>> {
    let deadline = Instant::now() + Duration::from_millis(20_000);
    let mut git = Command::new("git");
    sb_log::runtime_paths::apply_env(&mut git);
    let mut child = git
        .args(["-C", project_root, "ls-files", "--", ACCEPTANCE_DIR])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let (output, errors) = (drain(child.stdout.take()?), drain(child.stderr.take()?));
    let read = |pipe: mpsc::Receiver<Vec<u8>>| {
        pipe.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .ok()
    };
    let (output, errors) = (read(output), read(errors));
    if let Some(errors) = &errors {
        let _ = std::io::stderr().write_all(&errors[..errors.len().min(MAX_BUFFER)]);
    }
    let output = output
        .filter(|bytes| bytes.len() <= MAX_BUFFER)
        .filter(|_| errors.is_some_and(|bytes| bytes.len() <= MAX_BUFFER));
    let mut status = None;
    while output.is_some() && status.is_none() && Instant::now() < deadline {
        status = child.try_wait().ok()?;
        if status.is_none() {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    if status.is_none() {
        terminate(&mut child);
        let _ = child.wait();
    }
    output.filter(|_| status.is_some_and(|s| s.success()))
}

/// Reads a pipe on a thread of its own, as far as one byte past `maxBuffer`.
fn drain(pipe: impl std::io::Read + Send + 'static) -> mpsc::Receiver<Vec<u8>> {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.take(MAX_BUFFER as u64 + 1).read_to_end(&mut bytes);
        let _ = send.send(bytes);
    });
    receive
}

/// What `store` read: the stored checks, or why they could not be read.
#[derive(Clone, Copy)]
pub struct StoredAcceptance<'a> {
    pub sources: &'a [AcceptanceSource],
    pub error: Option<&'a str>,
}

/// On, before the envelope commit: the stored checks over whatever the folder holds, so the commit
/// and the measurement both see the system's bytes. What differed, and any worker file outside
/// the folder that could answer for a check, is returned as tamper. Nothing is written for a
/// campaign that has no committed checks yet.
pub async fn restore_committed_acceptance(
    project_root: &str,
    campaign_id: &str,
    stored: StoredAcceptance<'_>,
) -> Vec<String> {
    if stored.error.is_some() || stored.sources.is_empty() {
        return Vec::new();
    }
    // Checks stored while the gate ran in shadow were never committed: their absence is not
    // tamper.
    let committed = match committed_files(project_root) {
        Some(listed) => !sb_js::trim(&String::from_utf8_lossy(&listed)).is_empty(),
        None => Path::new(&sb_js::path::join(&[project_root, ACCEPTANCE_DIR])).exists(),
    };
    if !committed {
        return Vec::new();
    }
    let mut writes = AcceptanceFolderWrites::new(project_root);
    let restored = writes.around(|| {
        restore_acceptance(
            project_root,
            stored.sources,
            AcceptanceMaterializeMode::Committed,
            &AcceptanceHarness::default(),
        )
    });
    let tamper = match restored {
        Ok(synced) => synced.tamper,
        Err(error) => {
            let mut meta = Meta::new();
            meta.insert("id", campaign_id);
            meta.insert("error", error.to_string());
            let _ = get_logger_safe().warn(
                "The acceptance checks could not be restored before the milestone commit",
                Some(meta),
            );
            Vec::new()
        }
    };
    start(index_changed_files(
        checkout_code_index(project_root),
        project_root.to_owned(),
        writes.take(),
        ACCEPTANCE_CHECKS,
        INDEX_WAIT_MS,
    ))
    .await;
    tamper
}
