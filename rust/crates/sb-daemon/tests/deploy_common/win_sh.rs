//! Lays `<script>.exe` beside a `sh` script, so that a spawn of the script's name runs it.
//! `sb-app`'s `win_fakes::beside`, whose module finds its sources from its own crate only.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use sb_replay::TempDir;

/// `script` has no extension: a spawn of such a name looks for `.com` and `.exe`.
pub fn beside(script: &Path) {
    static SHIM: OnceLock<(TempDir, PathBuf)> = OnceLock::new();
    let (_, shim) = SHIM.get_or_init(|| {
        let folder = TempDir::new().unwrap();
        let named = PathBuf::from(folder.join("sh.path"));
        std::fs::write(&named, sh().to_str().unwrap()).unwrap();
        let shim = PathBuf::from(folder.join("shim.exe"));
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../sb-app/tests/win_fakes/sh.rs");
        let made = Command::new("rustc")
            .args(["--edition", "2024", "-o"])
            .arg(&shim)
            .arg(source)
            .env("SB_SH_PATH", &named)
            .status()
            .unwrap();
        assert!(made.success(), "the shim was not built");
        (folder, shim)
    });
    std::fs::copy(shim, script.with_extension("exe")).unwrap();
}

/// The `sh` of the Git for Windows whose `git.exe` is on PATH.
fn sh() -> PathBuf {
    let path = std::env::var_os("PATH").unwrap();
    std::env::split_paths(&path)
        .filter(|dir| dir.join("git.exe").is_file())
        .filter_map(|dir| Some(dir.parent()?.join("usr/bin/sh.exe")))
        .find(|sh| sh.is_file())
        .expect("Git for Windows holds no sh")
}
