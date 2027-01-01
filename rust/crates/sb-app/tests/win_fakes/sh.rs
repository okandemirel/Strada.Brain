//! A stand-in of the recordings that is a `sh` script, as a Windows program: `<name>.exe` runs
//! the script `<name>` beside it with the `sh` of Git for Windows.

use std::path::PathBuf;
use std::process::{Command, exit};

fn main() {
    let own = std::env::current_exe().unwrap();
    // Git for Windows holds `sh` two folders beside the `git.exe` that PATH names.
    let sh = PathBuf::from(include_str!(env!("SB_SH_PATH")).trim());
    let mut path = std::ffi::OsString::from(sh.parent().unwrap());
    path.push(";");
    path.push(std::env::var_os("PATH").unwrap_or_default());
    let status = Command::new(&sh)
        .arg(own.with_extension(""))
        .args(std::env::args_os().skip(1))
        .env("PATH", path)
        .status()
        .unwrap();
    exit(status.code().unwrap_or(1));
}
