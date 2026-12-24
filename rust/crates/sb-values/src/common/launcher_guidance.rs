//! `common/launcher-guidance.ts`. `platform` is a value of `process.platform`.

use sb_js::path;

/// `process.platform` of the running process.
pub fn process_platform() -> &'static str {
    if cfg!(target_os = "windows") {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    }
}

pub fn get_source_launcher_command(platform: &str) -> &'static str {
    if platform == "win32" {
        ".\\strada.ps1"
    } else {
        "./strada"
    }
}

pub fn get_source_install_command(platform: &str) -> String {
    format!("{} install-command", get_source_launcher_command(platform))
}

pub fn get_source_doctor_command(platform: &str) -> String {
    format!("{} doctor", get_source_launcher_command(platform))
}

/// `mode` is `web` or `terminal`.
pub fn get_source_setup_command(platform: &str, mode: Option<&str>) -> String {
    let launcher = get_source_launcher_command(platform);
    match mode.filter(|m| !m.is_empty()) {
        None => format!("{launcher} setup"),
        Some(mode) => format!("{launcher} setup --{mode}"),
    }
}

pub fn get_bare_command(args: &[&str]) -> String {
    let mut words = vec!["strada"];
    words.extend_from_slice(args);
    words.join(" ")
}

/// `local_app_data` is `env.LOCALAPPDATA`, `home_dir` is `os.homedir()`. The join is the one of
/// the host, which the POSIX `path` module stands for.
pub fn get_windows_install_bin_dir(local_app_data: Option<&str>, home_dir: &str) -> String {
    let base = match local_app_data.filter(|v| !v.is_empty()) {
        Some(value) => value.to_owned(),
        None => path::join(&[home_dir, "AppData", "Local"]),
    };
    path::join(&[&base, "Strada", "bin"])
}

pub fn get_packaged_app_home_description(platform: &str) -> &'static str {
    if platform == "win32" {
        "%LOCALAPPDATA%\\Strada"
    } else {
        "~/.strada"
    }
}

pub fn get_platform_install_command_guidance(
    platform: &str,
    local_app_data: Option<&str>,
    home_dir: &str,
) -> Vec<String> {
    if platform != "win32" {
        return Vec::new();
    }
    let install_dir = get_windows_install_bin_dir(local_app_data, home_dir);
    vec![
        format!("PowerShell: $env:PATH = \"{install_dir};$env:PATH\""),
        format!("CMD:        set PATH={install_dir};%PATH%"),
    ]
}
