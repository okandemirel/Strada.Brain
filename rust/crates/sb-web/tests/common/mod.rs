//! What the ported test files share.

#![allow(dead_code)]

use std::cell::Cell;
use std::path::PathBuf;

thread_local! {
    static NEXT: Cell<u32> = const { Cell::new(0) };
}

/// `mkdtempSync(join(tmpdir(), prefix))`, removed when dropped. The path has no link in it, so
/// that it compares equal to a `realpathSync` of itself on macOS too.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(prefix: &str) -> Self {
        let base = sb_log::node_fs::canonicalize(std::env::temp_dir()).unwrap();
        loop {
            let n = NEXT.get();
            NEXT.set(n + 1);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos();
            let dir = base.join(format!("{prefix}{}-{nanos}-{n}", std::process::id()));
            match std::fs::create_dir(&dir) {
                Ok(()) => return Self(dir),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => panic!("{e}"),
            }
        }
    }

    pub fn path(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }

    pub fn join(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub mod web;
