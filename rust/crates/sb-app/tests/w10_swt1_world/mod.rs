//! An install of its own for the tests that run the program.
// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use sb_js::json::Value;
use sb_replay::TempDir;

pub fn repository() -> PathBuf {
    sb_log::node_fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")).unwrap()
}

/// An install of its own, the program inside it, as the updater writes into a git install.
pub struct Install {
    _folder: TempDir,
    pub root: String,
    #[allow(
        dead_code,
        reason = "not every test binary that has this module masks it"
    )]
    pub version: String,
}

impl Install {
    pub fn new() -> Self {
        let folder = TempDir::new().unwrap();
        let root = folder.path();
        let repository = repository();
        fs::copy(
            repository.join("package.json"),
            format!("{root}/package.json"),
        )
        .unwrap();
        for part in ["src", "scripts"] {
            symlink(repository.join(part), format!("{root}/{part}")).unwrap();
        }
        fs::create_dir_all(format!("{root}/dist")).unwrap();
        // The build copies the bundled skills beside the compiled modules.
        symlink(repository.join("src/skills"), format!("{root}/dist/skills")).unwrap();
        fs::write(format!("{root}/dist/index.js"), "").unwrap();
        fs::create_dir_all(format!("{root}/node_modules")).unwrap();
        let program = format!("{root}/strada-program");
        let built = env!("CARGO_BIN_EXE_strada");
        if fs::hard_link(built, &program).is_err() {
            fs::copy(built, &program).unwrap();
        }
        let package = fs::read_to_string(format!("{root}/package.json")).unwrap();
        let version = sb_js::json::parse(&package)
            .unwrap()
            .get("version")
            .and_then(Value::as_str)
            .unwrap()
            .to_string_lossy();
        Install {
            _folder: folder,
            root,
            version,
        }
    }
}
