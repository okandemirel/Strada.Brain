//! `node/standin.mjs` on the replaying side: a program that runs a `/bin/sh` script.

use std::io;
use std::path::Path;

/// Writes the stand-in `name` into `dir`: a `#!/bin/sh` script of `body`.
#[cfg(unix)]
pub fn stand_in(dir: &Path, name: &str, body: &str) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}"))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
}

/// Writes the stand-in `name` into `dir`: `<name>.sh` of `body` and beside it `<name>.exe`, the
/// launcher of `node/standin.rs`, compiled once for this process.
#[cfg(windows)]
pub fn stand_in(dir: &Path, name: &str, body: &str) -> io::Result<()> {
    // Git's `sh` names folders its own way: what a script prints of `pwd` is Windows' spelling.
    let body = body.replace("$(pwd -P)", "$(cygpath -m \"$(pwd -P)\")");
    std::fs::write(dir.join(format!("{name}.sh")), format!("#!/bin/sh\n{body}"))?;
    // `npm` is asked for as `npm.cmd` there, through the command processor.
    if name == "npm" {
        std::fs::write(dir.join("npm.cmd"), "@\"%~dp0npm.exe\" %*\r\n")?;
    }
    std::fs::copy(launcher()?, dir.join(format!("{name}.exe"))).map(|_| ())
}

#[cfg(windows)]
fn launcher() -> io::Result<&'static Path> {
    use std::path::PathBuf;
    use std::sync::{Mutex, OnceLock};
    static LAUNCHER: OnceLock<PathBuf> = OnceLock::new();
    // Tests of one program run beside each other: one compiles, the others wait for it.
    static BUILDING: Mutex<()> = Mutex::new(());
    let _one = BUILDING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(built) = LAUNCHER.get() {
        return Ok(built);
    }
    let dir = std::env::temp_dir().join(format!("sb-standin-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let exe = dir.join("launcher.exe");
    let programs = std::env::var_os("PROGRAMFILES").unwrap_or_default();
    let status = std::process::Command::new("rustc")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/node/standin.rs"))
        .args(["--edition", "2024", "-o"])
        .arg(&exe)
        .env("SB_SH", Path::new(&programs).join(r"Git\usr\bin\sh.exe"))
        .status()?;
    if !status.success() {
        return Err(io::Error::other("the stand-in launcher did not compile"));
    }
    Ok(LAUNCHER.get_or_init(|| exe))
}
