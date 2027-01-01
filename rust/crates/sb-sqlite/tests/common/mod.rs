// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// A folder of its own, removed with it.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sb-sqlite-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Without the `\\?\` Windows puts before a real path, under which `/` is no separator.
        TempDir(sb_log::node_fs::canonicalize(dir).unwrap())
    }

    pub fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }

    /// The folder itself for `""`.
    pub fn join(&self, relative: &str) -> String {
        if relative.is_empty() {
            self.path().to_owned()
        } else {
            format!("{}/{relative}", self.path())
        }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-sqlite")
        .join(name)
}
