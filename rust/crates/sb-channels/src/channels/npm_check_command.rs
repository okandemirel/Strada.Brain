//! `channels/npm-check-command.ts`: how a portal "verify" check runs `npm run build|test`.

use sb_config::config::config::get_cached_config;
use sb_contracts::AppError;
use sb_log::node_fs;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NpmCheckType {
    Build,
    Test,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NpmCheckInvocation {
    pub command: String,
    pub args: Vec<String>,
    pub shell: bool,
}

/// `process.platform`.
fn process_platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

/// The spawn arguments for `npm run <check_type>` on `platform` (this process's by default).
pub fn npm_check_invocation(
    check_type: NpmCheckType,
    platform: Option<&str>,
) -> NpmCheckInvocation {
    let script = match check_type {
        NpmCheckType::Build => "build",
        NpmCheckType::Test => "test",
    };
    if platform.unwrap_or(process_platform()) == "win32" {
        NpmCheckInvocation {
            command: format!("npm.cmd run {script}"),
            args: Vec::new(),
            shell: true,
        }
    } else {
        NpmCheckInvocation {
            command: "npm".to_owned(),
            args: vec!["run".to_owned(), script.to_owned()],
            shell: false,
        }
    }
}

/// The directory a verify check runs in: the configured project, else the working directory.
pub fn npm_check_cwd() -> Result<String, AppError> {
    if let Some(config) = get_cached_config() {
        return Ok(config.unity_project_path.clone());
    }
    // `process.cwd()` throws where the working directory is gone.
    std::env::current_dir()
        .map(|dir| dir.to_string_lossy().into_owned())
        .map_err(|error| {
            let reason = node_fs::reason(&error);
            let (code, what) = reason.split_once(": ").unwrap_or((&reason, ""));
            AppError::new(format!(
                "{code}: process.cwd failed with error {what}, the current working directory was \
                 likely removed without changing the working directory, uv_cwd"
            ))
        })
}
