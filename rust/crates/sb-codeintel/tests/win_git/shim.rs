//! `git.exe` for a fake git that is a `sh` script: runs the script `git` beside it with the `sh`
//! of Git for Windows. A spawn on Windows finds an `.exe`, never a script.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Command, exit};

fn main() {
    let own = std::env::current_exe().expect("own path");
    let sh = PathBuf::from(env!("SB_SH"));
    // The tools the scripts call (`cat`, `cp`, `basename`) lie beside `sh`.
    let mut path = OsString::from(sh.parent().expect("sh folder"));
    path.push(";");
    path.push(std::env::var_os("PATH").unwrap_or_default());
    // `basename` and `dirname` cut at `/` only.
    let args = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().replace('\\', "/"));
    let status = Command::new(&sh)
        .arg(own.with_extension(""))
        .args(args)
        .env("PATH", path)
        .status()
        .expect("sh");
    exit(status.code().unwrap_or(1));
}
