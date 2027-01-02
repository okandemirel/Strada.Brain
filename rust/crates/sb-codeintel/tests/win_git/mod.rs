//! Makes a `sh` fake git in a folder answer on Windows too, and dates folders there.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;

use sb_replay::TempDir;

/// Puts `bin`, which holds the script `git`, first on `PATH`.
pub fn first_on_path(bin: &TempDir) {
    #[cfg(windows)]
    std::fs::copy(shim(), bin.join("git.exe")).unwrap();
    let old = std::env::var_os("PATH").unwrap_or_default();
    let folders = std::iter::once(PathBuf::from(bin.path())).chain(std::env::split_paths(&old));
    let path = std::env::join_paths(folders).unwrap();
    // SAFETY: the callers are test binaries with one test, or wait here through one `OnceLock`
    // before any test of theirs reads the environment.
    #[allow(unsafe_code, clippy::disallowed_methods)]
    unsafe {
        std::env::set_var("PATH", path);
    }
}

/// `shim.rs`, built once for the `sh` of the Git for Windows whose `git.exe` is on `PATH`.
#[cfg(windows)]
fn shim() -> &'static str {
    static BUILT: std::sync::OnceLock<(TempDir, String)> = std::sync::OnceLock::new();
    let (_, built) = BUILT.get_or_init(|| {
        let path = std::env::var_os("PATH").unwrap();
        let sh = std::env::split_paths(&path)
            .filter(|dir| dir.join("git.exe").is_file())
            .filter_map(|dir| Some(dir.parent()?.join("usr").join("bin").join("sh.exe")))
            .find(|sh| sh.is_file())
            .expect("Git for Windows holds no sh");
        let folder = TempDir::new().unwrap();
        let built = folder.join("shim.exe");
        let made = std::process::Command::new("rustc")
            .args(["--edition", "2024", "-o", &built])
            .arg(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/win_git/shim.rs"))
            .env("SB_SH", &sh)
            .status()
            .unwrap();
        assert!(made.success(), "the shim was not built");
        (folder, built)
    });
    built
}

/// Gives a file or a folder this modification time.
pub fn set_time(path: &str, then: std::time::SystemTime) {
    let mut options = std::fs::OpenOptions::new();
    #[cfg(not(windows))]
    options.read(true);
    // A folder is opened for writing only with the flag that names it as one.
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        options.write(true).custom_flags(0x0200_0000);
    }
    options.open(path).unwrap().set_modified(then).unwrap();
}
