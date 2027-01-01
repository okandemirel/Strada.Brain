//! Builds `fake.rs` once and lays it in a folder under the names the boots must not reach.

use std::path::Path;
use std::process::Command;

pub fn lay(folder: &Path) {
    std::fs::create_dir_all(folder).unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/win_fakes/fake.rs");
    let built = folder.join("git.exe");
    let made = Command::new("rustc")
        .args(["--edition", "2024", "-o"])
        .arg(&built)
        .arg(source)
        .status()
        .unwrap();
    assert!(made.success(), "the fake was not built");
    for name in ["claude", "codex", "gh", "npm", "dotnet"] {
        std::fs::copy(&built, folder.join(format!("{name}.exe"))).unwrap();
        // The original spells some of them `<name>.cmd` on Windows. A call is written down.
        let called = folder.join("called.txt");
        let stub = format!(
            "@echo {name} %*>> \"{}\"\r\n@exit /b 99\r\n",
            called.display()
        );
        std::fs::write(folder.join(format!("{name}.cmd")), stub).unwrap();
    }
}

/// Lays `<script>.exe` beside a `sh` script, so that a spawn of its name runs it.
#[allow(dead_code)]
pub fn beside(script: &Path) {
    static SHIM: std::sync::OnceLock<(sb_replay::TempDir, std::path::PathBuf)> =
        std::sync::OnceLock::new();
    let (_, shim) = SHIM.get_or_init(|| {
        let folder = sb_replay::TempDir::new().unwrap();
        let named = Path::new(&folder.join("sh.path")).to_owned();
        std::fs::write(&named, sh().to_str().unwrap()).unwrap();
        let shim = Path::new(&folder.join("shim.exe")).to_owned();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/win_fakes/sh.rs");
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

/// A `sh` stand-in as a program by its name: [`beside`] for a spawn, and a `.cmd` for a call
/// through the command processor, which looks for `npm.cmd`.
#[allow(dead_code)]
pub fn program(script: &Path) {
    beside(script);
    let name = script.file_name().unwrap().to_string_lossy();
    let forward = format!("@\"%~dp0{name}.exe\" %*\r\n");
    std::fs::write(script.with_extension("cmd"), forward).unwrap();
}

/// The `sh` of the Git for Windows whose `git.exe` is on PATH.
#[allow(dead_code)]
pub fn sh() -> std::path::PathBuf {
    let path = std::env::var_os("PATH").unwrap();
    std::env::split_paths(&path)
        .filter(|dir| dir.join("git.exe").is_file())
        .filter_map(|dir| Some(dir.parent()?.join("usr/bin/sh.exe")))
        .find(|sh| sh.is_file())
        .expect("Git for Windows holds no sh")
}
