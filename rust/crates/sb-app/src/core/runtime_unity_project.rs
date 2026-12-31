//! Which Unity project the run is scoped to, and which editors are open
//! (`core/runtime-unity-project.ts`).

use std::rc::Rc;

use sb_js::jsre::{self, RegExp};
use sb_js::{to_lower_case, trim};
use sb_providers::common::cli_process::{SpawnSync, SyncOptions, SyncStdio};

/// What a test replaces.
#[derive(Clone)]
#[allow(clippy::type_complexity)]
pub struct RuntimeUnityProjectDeps {
    pub spawn_sync: Rc<dyn SpawnSync>,
    /// `process.platform` names: `win32`, `darwin`, `linux`.
    pub platform: Option<String>,
    pub exists_sync: Option<Rc<dyn Fn(&str) -> bool>>,
    pub is_directory: Option<Rc<dyn Fn(&str) -> bool>>,
}

impl RuntimeUnityProjectDeps {
    pub fn new(spawn_sync: Rc<dyn SpawnSync>) -> Self {
        Self {
            spawn_sync,
            platform: None,
            exists_sync: None,
            is_directory: None,
        }
    }
}

/// The resolution; `source` has one value, `configured`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeUnityProjectResolution {
    pub configured_project_path: String,
    pub effective_project_path: String,
    pub detected_project_paths: Vec<String>,
    pub source: &'static str,
    pub notice: Option<String>,
}

/// `os.platform()`.
fn os_platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

fn normalize_project_path(project_path: &str, platform: &str) -> String {
    let normalized = if cfg!(windows) {
        sb_js::path::win32::normalize(project_path)
    } else {
        sb_js::path::normalize(project_path)
    };
    let normalized = normalized.trim_end_matches(['\\', '/']);
    if platform == "win32" {
        to_lower_case(normalized)
    } else {
        normalized.to_owned()
    }
}

pub fn parse_unity_project_path_from_command_line(command_line: &str) -> Option<String> {
    let mut pattern: RegExp = jsre::fixed(r"(?:^|\s)-projectpath\s+(.+?)(?=\s+-[A-Za-z]|$)", "i");
    let input: Vec<u16> = command_line.encode_utf16().collect();
    let found = pattern.exec(&input)?;
    let group = found.group(&input, 1).filter(|g| !g.is_empty())?;
    let text = String::from_utf16_lossy(group);
    let mut path = trim(&text);
    path = path.strip_prefix(['\'', '"']).unwrap_or(path);
    path = path.strip_suffix(['\'', '"']).unwrap_or(path);
    Some(path.to_owned())
}

fn unity_command_lines(platform: &str, spawn_sync: &dyn SpawnSync) -> Vec<String> {
    let (command, args): (&str, &[&str]) = if platform == "win32" {
        (
            "powershell.exe",
            &[
                "-NoProfile",
                "-Command",
                "Get-CimInstance Win32_Process | Where-Object {$_.Name -like 'Unity*'} | Select-Object -ExpandProperty CommandLine",
            ],
        )
    } else {
        ("ps", &["-ax", "-o", "command="])
    };
    let options = SyncOptions {
        stdio: SyncStdio::Pipe,
        utf8: true,
        shell: None,
        timeout: 0.0,
    };
    match spawn_sync.spawn_sync(command, args, options) {
        // The last piece ends at no line feed, so its carriage return stays.
        Ok(result) if result.error.is_none() && result.status == Some(0) => result
            .stdout
            .unwrap_or_default()
            .replace("\r\n", "\n")
            .split('\n')
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

fn default_is_directory(path: &str) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_dir())
}

pub fn detect_active_unity_project_paths(deps: &RuntimeUnityProjectDeps) -> Vec<String> {
    let platform = deps.platform.as_deref().unwrap_or_else(|| os_platform());
    let exists = |path: &str| match &deps.exists_sync {
        Some(exists) => exists(path),
        None => std::path::Path::new(path).exists(),
    };
    let is_directory = |path: &str| match &deps.is_directory {
        Some(is_directory) => is_directory(path),
        None => default_is_directory(path),
    };
    let command_lines = unity_command_lines(platform, deps.spawn_sync.as_ref());
    let mut seen = std::collections::HashSet::new();
    let mut detected = Vec::new();
    for command_line in command_lines {
        let Some(project_path) = parse_unity_project_path_from_command_line(&command_line) else {
            continue;
        };
        if project_path.is_empty() || !exists(&project_path) || !is_directory(&project_path) {
            continue;
        }
        if seen.insert(normalize_project_path(&project_path, platform)) {
            detected.push(project_path);
        }
    }
    detected
}

pub fn resolve_runtime_unity_project_path(
    configured_project_path: &str,
    deps: &RuntimeUnityProjectDeps,
) -> RuntimeUnityProjectResolution {
    let platform = deps.platform.as_deref().unwrap_or_else(|| os_platform());
    let detected = detect_active_unity_project_paths(deps);
    let configured_normalized = normalize_project_path(configured_project_path, platform);
    let matches_active = detected
        .iter()
        .any(|p| normalize_project_path(p, platform) == configured_normalized);
    let notice = match detected.as_slice() {
        _ if matches_active => None,
        [] => None,
        [active] => Some(format!(
            "Configured UNITY_PROJECT_PATH points to {configured_project_path}, \
             but the only active Unity editor project is {active}. \
             Strada will stay scoped to the configured project; update setup if you intended to switch projects."
        )),
        several => Some(format!(
            "Configured UNITY_PROJECT_PATH points to {configured_project_path}, \
             but active Unity editors were detected for {}. \
             Strada kept the configured project because the active editor selection is ambiguous.",
            several.join(", ")
        )),
    };
    RuntimeUnityProjectResolution {
        configured_project_path: configured_project_path.to_owned(),
        effective_project_path: configured_project_path.to_owned(),
        detected_project_paths: detected,
        source: "configured",
        notice,
    }
}
