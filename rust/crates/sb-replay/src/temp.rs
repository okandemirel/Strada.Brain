//! A scratch folder for a test.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// The path without the `\\?\` Windows writes before a resolved one: programs take it for another.
fn plain(real: std::path::PathBuf) -> std::path::PathBuf {
    match real.to_str().and_then(|p| p.strip_prefix(r"\\?\")) {
        Some(short) if cfg!(windows) => std::path::PathBuf::from(short),
        _ => real,
    }
}

/// A folder of its own, links resolved, removed with it.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> std::io::Result<Self> {
        Self::named(|pid, n| format!("sb-test-{pid}-{n}"))
    }

    /// As [`TempDir::new`], for a test whose result reads the words of the folder's path: no
    /// two digits of the process or the count lie side by side (`sb-test-4-2-1.7`).
    pub fn spelled_apart() -> std::io::Result<Self> {
        let apart = |id: u32| {
            let digits: Vec<String> = id.to_string().chars().map(String::from).collect();
            digits.join("-")
        };
        Self::named(|pid, n| format!("sb-test-{}.{}", apart(pid), apart(n)))
    }

    /// The folder `path`, made anew, removed with it. For a recording, whose result reads the
    /// path: it is the same in every run.
    pub fn fixed(path: &str) -> std::io::Result<Self> {
        let dir = PathBuf::from(path);
        if dir.exists() {
            remove_tree(&dir)?;
        }
        std::fs::create_dir_all(&dir)?;
        Ok(TempDir(plain(std::fs::canonicalize(dir)?)))
    }

    fn named(name: impl Fn(u32, u32) -> String) -> std::io::Result<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(name(
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        if dir.exists() {
            std::fs::remove_dir_all(&dir)?;
        }
        std::fs::create_dir_all(&dir)?;
        Ok(TempDir(plain(std::fs::canonicalize(dir)?)))
    }

    pub fn path(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }

    pub fn join(&self, relative: &str) -> String {
        format!("{}/{relative}", self.path())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = remove_tree(&self.0);
    }
}

/// Removes a tree, also one with a folder a test run closed to its owner.
pub(crate) fn remove_tree(path: &Path) -> std::io::Result<()> {
    if std::fs::remove_dir_all(path).is_ok() {
        return Ok(());
    }
    #[cfg(unix)]
    open_folders(path);
    std::fs::remove_dir_all(path)
}

/// Gives the owner every folder under `path` back, links not followed. What cannot be done
/// here shows when the tree is removed.
#[cfg(unix)]
fn open_folders(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(found) = std::fs::symlink_metadata(path) else {
        return;
    };
    if !found.is_dir() {
        return;
    }
    let mode = found.permissions().mode() | 0o700;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
        open_folders(&entry.path());
    }
}

/// The variable that keeps this process's archive of failed tool calls under the temp folder, not
/// in the home folder of whoever runs the tests.
pub fn tool_failure_env() -> [(String, String); 1] {
    let dir = std::env::temp_dir().join(format!("sb-tool-failures-{}", std::process::id()));
    [(
        "STRADA_TOOL_FAILURE_DIR".to_owned(),
        dir.to_string_lossy().into_owned(),
    )]
}
