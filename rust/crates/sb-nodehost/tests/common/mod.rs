//! What the integration tests of this crate share.

// Each test binary uses its own part of this.
#![allow(dead_code, clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_nodehost::helper::{Helper, HelperSpec};

/// A folder of its own, removed when dropped.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(label: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "sb-nodehost-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(&path).unwrap();
        Self(fs::canonicalize(path).unwrap())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn at(&self, relative: &str) -> String {
        self.0.join(relative).to_str().unwrap().to_owned()
    }

    /// Writes a file, making its folders.
    pub fn write(&self, relative: &str, content: &str) -> String {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        self.at(relative)
    }

    pub fn dir(&self, relative: &str) -> String {
        fs::create_dir_all(self.0.join(relative)).unwrap();
        self.at(relative)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn helper_spec() -> HelperSpec {
    HelperSpec {
        node: "node".to_owned(),
        script: format!("{}/nodehost/host.mjs", env!("CARGO_MANIFEST_DIR")),
        cwd: None,
    }
}

pub fn helper() -> Helper {
    Helper::new(helper_spec())
}

pub fn context() -> ToolContext {
    ToolContext {
        project_path: "/tmp".to_owned(),
        working_directory: "/tmp".to_owned(),
        read_only: false,
        ..ToolContext::default()
    }
}

pub mod node1;
