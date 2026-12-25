//! The `.cmd` and `.ps1` wrappers.

use std::path::Path;
use std::process::Stdio;

use sb_log::runtime_paths::Env;

use super::super::context::{Launcher, said};
use super::super::path;
pub use super::windows_text::CMD_NODE_DOWNLOAD_POWERSHELL;
use super::windows_text::{
    CMD_BEFORE_DOWNLOAD, CMD_HEAD, CMD_TAIL, POWERSHELL_HEAD, POWERSHELL_TAIL,
};

pub fn quote_powershell_single(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

pub fn quote_cmd_double(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

/// `getWindowsLocalAppData`.
pub fn local_app_data(env: &Env, home_dir: &str) -> String {
    said(env.get("LOCALAPPDATA").map(String::as_str)).map_or_else(
        || path::join(&[home_dir, "AppData", "Local"]),
        str::to_owned,
    )
}

/// `getWindowsInstallDir`.
pub fn install_dir(env: &Env, home_dir: &str) -> String {
    path::join(&[&local_app_data(env, home_dir), "Strada", "bin"])
}

/// `buildCmdWrapper()`.
pub fn cmd_wrapper(root_dir: &str) -> String {
    let launcher = path::join(&[root_dir, "scripts", "source-launcher.mjs"]);
    format!("{CMD_HEAD}{launcher}{CMD_BEFORE_DOWNLOAD}{CMD_NODE_DOWNLOAD_POWERSHELL}{CMD_TAIL}")
}

/// `buildPowerShellWrapper()`.
pub fn powershell_wrapper(root_dir: &str) -> String {
    let launcher =
        quote_powershell_single(&path::join(&[root_dir, "scripts", "source-launcher.mjs"]));
    format!("{POWERSHELL_HEAD}{launcher}{POWERSHELL_TAIL}")
}

/// `defaultWindowsDeferredDelete`: a detached `cmd.exe` removes the files once this process
/// has ended. A `cmd.exe` that cannot be started says so only later, to nobody.
pub fn deferred_delete(launcher: &Launcher, targets: &[String], install_dir: &str) -> bool {
    let existing: Vec<&String> = targets.iter().filter(|t| Path::new(t).exists()).collect();
    if existing.is_empty() {
        return false;
    }
    let deletes = existing
        .iter()
        .map(|t| format!("del /f /q {} >nul 2>nul", quote_cmd_double(t)))
        .collect::<Vec<_>>()
        .join(" & ");
    let dir = quote_cmd_double(install_dir);
    let script =
        format!("ping 127.0.0.1 -n 3 >nul & {deletes} & if exist {dir} rd {dir} >nul 2>nul");
    let mut command = launcher.command("cmd.exe");
    command
        .args(["/d", "/s", "/c", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW.
        command.creation_flags(0x0000_0008 | 0x0000_0200 | 0x0800_0000);
    }
    // The child is left to run: `unref`.
    drop(command.spawn());
    true
}
