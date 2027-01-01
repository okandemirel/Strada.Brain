//! `PATH`: the Windows user variable and the block in a shell profile.

use std::path::Path;
use std::process::Stdio;

use sb_js::Regex;
use sb_log::node_fs;
use sb_log::runtime_paths::{Env, Platform};

use super::bindings::windows::quote_powershell_single;
use super::context::{Launcher, LauncherError, said};
use super::path;

pub const MANAGED_BLOCK_START: &str = "# >>> Strada command >>>";
pub const MANAGED_BLOCK_END: &str = "# <<< Strada command <<<";

fn without_trailing_separators(value: &str) -> &str {
    value.trim_end_matches(['\\', '/'])
}

fn normalize_windows_entry(value: &str) -> String {
    sb_js::to_lower_case(without_trailing_separators(value))
}

/// `normalizePathForComparison`.
fn normalize_for_comparison(value: &str, platform: Platform) -> String {
    let cwd = || sb_log::runtime_paths::safe_current_working_directory("/");
    match platform {
        Platform::Win32 => normalize_windows_entry(&sb_js::path::win32::resolve(&[value], cwd)),
        Platform::Posix => {
            without_trailing_separators(&sb_js::path::resolve(&[value], cwd)).to_owned()
        }
    }
}

/// `pathsEqual`.
pub fn paths_equal(left: &str, right: &str, platform: Platform) -> bool {
    normalize_for_comparison(left, platform) == normalize_for_comparison(right, platform)
}

/// `isWithinPath`.
pub fn is_within(target: &str, parent: &str) -> bool {
    let relative = path::relative(parent, target);
    relative.is_empty() || (!relative.starts_with("..") && !path::is_absolute(&relative))
}

/// What a change of the Windows user `PATH` came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathUpdate {
    pub updated: bool,
    pub path: String,
}

fn entries(current: &str) -> impl Iterator<Item = &str> {
    current
        .split(';')
        .map(sb_js::trim)
        .filter(|entry| !entry.is_empty())
}

/// `mergeWindowsUserPath`.
pub fn merge_windows_user_path(existing: Option<&str>, install_dir: &str) -> PathUpdate {
    let current = sb_js::trim(existing.unwrap_or_default());
    let wanted = normalize_windows_entry(install_dir);
    if entries(current).any(|entry| normalize_windows_entry(entry) == wanted) {
        return PathUpdate {
            updated: false,
            path: current.to_owned(),
        };
    }
    PathUpdate {
        updated: true,
        path: if current.is_empty() {
            install_dir.to_owned()
        } else {
            format!("{install_dir};{current}")
        },
    }
}

/// `removeWindowsUserPath`.
pub fn remove_windows_user_path(existing: Option<&str>, install_dir: &str) -> PathUpdate {
    let current = sb_js::trim(existing.unwrap_or_default());
    if current.is_empty() {
        return PathUpdate {
            updated: false,
            path: String::new(),
        };
    }
    let unwanted = normalize_windows_entry(install_dir);
    let next = entries(current)
        .filter(|entry| normalize_windows_entry(entry) != unwanted)
        .collect::<Vec<_>>()
        .join(";");
    PathUpdate {
        updated: next != current,
        path: next,
    }
}

const POWERSHELL: [&str; 5] = [
    "-NoProfile",
    "-NonInteractive",
    "-ExecutionPolicy",
    "Bypass",
    "-Command",
];

/// The two `execFileSync` calls on `powershell.exe`: read the user `PATH`, and write it when
/// `change` says so.
fn change_user_path(
    launcher: &Launcher,
    change: impl FnOnce(&str) -> PathUpdate,
) -> Result<PathUpdate, LauncherError> {
    let failed = || LauncherError::Uncaught("Command failed: powershell.exe".to_owned());
    let read = launcher
        .command("powershell.exe")
        .args(POWERSHELL)
        .arg("[Environment]::GetEnvironmentVariable('Path','User')")
        .stderr(Stdio::inherit())
        .output()
        .map_err(|_| failed())?;
    if !read.status.success() {
        return Err(failed());
    }
    let existing = String::from_utf8_lossy(&read.stdout);
    let updated = change(sb_js::trim(&existing));
    if updated.updated {
        let script = format!(
            "[Environment]::SetEnvironmentVariable('Path', {}, 'User')",
            quote_powershell_single(&updated.path)
        );
        let written = launcher
            .command("powershell.exe")
            .args(POWERSHELL)
            .arg(script)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|_| failed())?;
        if !written.success() {
            return Err(failed());
        }
    }
    Ok(updated)
}

/// `defaultWindowsPathSync`.
pub fn sync_windows_path(
    launcher: &Launcher,
    install_dir: &str,
) -> Result<PathUpdate, LauncherError> {
    change_user_path(launcher, |existing| {
        merge_windows_user_path(Some(existing), install_dir)
    })
}

/// `defaultWindowsPathRemoveSync`.
pub fn remove_from_windows_path(
    launcher: &Launcher,
    install_dir: &str,
) -> Result<PathUpdate, LauncherError> {
    change_user_path(launcher, |existing| {
        remove_windows_user_path(Some(existing), install_dir)
    })
}

/// The shell and the profile it reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub shell_name: String,
    pub profile_path: String,
}

fn zsh_profile(env: &Env, home_dir: &str) -> String {
    let dir = said(env.get("ZDOTDIR").map(String::as_str)).unwrap_or(home_dir);
    path::join(&[dir, ".zshrc"])
}

fn fish_profile(env: &Env, home_dir: &str) -> String {
    let config = said(env.get("XDG_CONFIG_HOME").map(String::as_str))
        .map_or_else(|| path::join(&[home_dir, ".config"]), str::to_owned);
    path::join(&[&config, "fish", "conf.d", "strada.fish"])
}

/// `detectProfilePath`.
pub fn detect_profile(env: &Env, home_dir: &str) -> Profile {
    let shell = said(env.get("SHELL").map(String::as_str)).unwrap_or("sh");
    let shell_name = path::basename(shell).to_owned();
    let profile_path = match shell_name.as_str() {
        "fish" => fish_profile(env, home_dir),
        "bash" => {
            let profile = path::join(&[home_dir, ".bash_profile"]);
            if Path::new(&profile).exists() {
                profile
            } else {
                path::join(&[home_dir, ".bashrc"])
            }
        }
        "zsh" => zsh_profile(env, home_dir),
        _ => path::join(&[home_dir, ".profile"]),
    };
    Profile {
        shell_name,
        profile_path,
    }
}

/// `getManagedProfilePaths`: every profile a block may stand in, each once.
pub fn managed_profiles(env: &Env, home_dir: &str) -> Vec<String> {
    let all = [
        zsh_profile(env, home_dir),
        path::join(&[home_dir, ".bash_profile"]),
        path::join(&[home_dir, ".bashrc"]),
        path::join(&[home_dir, ".profile"]),
        fish_profile(env, home_dir),
        detect_profile(env, home_dir).profile_path,
    ];
    let mut paths: Vec<String> = Vec::new();
    for path in all {
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

fn fs_error(e: &std::io::Error, call: &str, path: Option<&str>) -> LauncherError {
    let reason = node_fs::reason(e);
    LauncherError::Uncaught(match path {
        Some(path) => format!("{reason}, {call} '{path}'"),
        None => format!("{reason}, {call}"),
    })
}

/// `readFileSync(path, "utf8")`.
pub(crate) fn read_text(file: &str) -> Result<String, LauncherError> {
    use std::io::Read;
    let mut handle = std::fs::File::open(file).map_err(|e| {
        // Windows refuses to open a directory; Node opens it and its read fails with `EISDIR`.
        if cfg!(windows)
            && e.kind() == std::io::ErrorKind::PermissionDenied
            && std::fs::metadata(file).is_ok_and(|m| m.is_dir())
        {
            fs_error(&node_fs::node_error("EISDIR"), "read", None)
        } else {
            fs_error(&e, "open", Some(file))
        }
    })?;
    let mut bytes = Vec::new();
    handle
        .read_to_end(&mut bytes)
        .map_err(|e| fs_error(&e, "read", None))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// `writeFileSync(path, content)`.
pub(crate) fn write_text(file: &str, content: &str) -> Result<(), LauncherError> {
    use std::io::Write;
    let mut handle = node_fs::create(file).map_err(|e| fs_error(&e, "open", Some(file)))?;
    handle
        .write_all(content.as_bytes())
        .map_err(|e| fs_error(&e, "write", None))
}

/// `writeFileSync`, then `chmodSync` when there is a mode.
pub(crate) fn write_text_file(
    file: &str,
    content: &str,
    mode: Option<u32>,
) -> Result<(), LauncherError> {
    write_text(file, content)?;
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(mode))
            .map_err(|e| fs_error(&e, "chmod", Some(file)))?;
    }
    #[cfg(not(unix))]
    let _ = mode;
    Ok(())
}

/// `mkdirSync(dir, { recursive: true })`.
pub(crate) fn make_dirs(dir: &str) -> Result<(), LauncherError> {
    node_fs::make_dirs(Path::new(dir)).map_err(|e| fs_error(&e, "mkdir", Some(dir)))
}

/// `appendManagedPathBlock`: false when the profile has a block already.
pub(crate) fn append_block(
    profile_path: &str,
    install_dir: &str,
    shell_name: &str,
) -> Result<bool, LauncherError> {
    make_dirs(&path::dirname(profile_path))?;
    let content = if Path::new(profile_path).exists() {
        read_text(profile_path)?
    } else {
        String::new()
    };
    if content.contains(MANAGED_BLOCK_START) {
        return Ok(false);
    }
    let block = if shell_name == "fish" {
        format!(
            "{MANAGED_BLOCK_START}\nif not contains \"{install_dir}\" $PATH\n    set -gx PATH \"{install_dir}\" $PATH\nend\n{MANAGED_BLOCK_END}\n"
        )
    } else {
        format!(
            "{MANAGED_BLOCK_START}\ncase \":$PATH:\" in\n  *:\"{install_dir}\":*) ;;\n  *) export PATH=\"{install_dir}:$PATH\" ;;\nesac\n{MANAGED_BLOCK_END}\n"
        )
    };
    let gap = if content.ends_with('\n') || content.is_empty() {
        ""
    } else {
        "\n"
    };
    write_text(profile_path, &format!("{content}{gap}{block}"))?;
    Ok(true)
}

/// `stripManagedPathBlock`.
fn strip_block(content: &str) -> Result<String, LauncherError> {
    let uncaught = |e: sb_js::JsError| LauncherError::Uncaught(e.message);
    // Neither marker holds a character a pattern reads as anything but itself.
    let source =
        format!("(?:\\r?\\n)?{MANAGED_BLOCK_START}[\\s\\S]*?{MANAGED_BLOCK_END}(?:\\r?\\n)?");
    let blocks = Regex::new(&source, "g")
        .map_err(uncaught)?
        .match_all(content)
        .map_err(uncaught)?;
    let units: Vec<u16> = content.encode_utf16().collect();
    let mut kept: Vec<u16> = Vec::new();
    let mut after = 0;
    for block in blocks {
        kept.extend(units.get(after..block.index).unwrap_or_default());
        if block.index != 0 {
            kept.push(u16::from(b'\n'));
        }
        let matched = block
            .groups
            .first()
            .and_then(Option::as_deref)
            .map_or(0, sb_js::len16);
        after = block.index + matched;
    }
    kept.extend(units.get(after..).unwrap_or_default());
    Ok(String::from_utf16_lossy(&kept))
}

/// `removeManagedPathBlock`: a profile that holds nothing else goes.
pub(crate) fn remove_block(profile_path: &str) -> Result<bool, LauncherError> {
    if !Path::new(profile_path).exists() {
        return Ok(false);
    }
    let content = read_text(profile_path)?;
    if !content.contains(MANAGED_BLOCK_START) {
        return Ok(false);
    }
    let updated = strip_block(&content)?;
    if sb_js::trim(&updated).is_empty() {
        super::purge::remove_path(profile_path, false)?;
        return Ok(true);
    }
    write_text(profile_path, &updated)?;
    Ok(true)
}
