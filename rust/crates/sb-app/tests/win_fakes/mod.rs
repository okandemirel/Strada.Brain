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
    }
}
