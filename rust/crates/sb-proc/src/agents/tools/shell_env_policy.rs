//! `src/agents/tools/shell-env-policy.ts`: what of the parent's environment a command the model
//! wrote is given. Default deny.

use std::collections::HashSet;

/// POSIX basics, Windows equivalents, toolchain and proxy variables, in the order of the set.
pub const SHELL_ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "PWD",
    "LANG",
    "LC_ALL",
    "TZ",
    "TMPDIR",
    "TERM",
    "SystemRoot",
    "windir",
    "COMSPEC",
    "PATHEXT",
    "SystemDrive",
    "HOMEDRIVE",
    "HOMEPATH",
    "USERPROFILE",
    "USERNAME",
    "USERDOMAIN",
    "APPDATA",
    "LOCALAPPDATA",
    "ProgramData",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "TEMP",
    "TMP",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
    "OS",
    "DOTNET_ROOT",
    "DOTNET_CLI_TELEMETRY_OPTOUT",
    "DOTNET_NOLOGO",
    "DOTNET_SKIP_FIRST_TIME_EXPERIENCE",
    "NUGET_PACKAGES",
    "MSBUILDDISABLENODEREUSE",
    "UNITY_PATH",
    "UNITY_VERSION",
    "CI",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
];

/// Proxy settings.
pub const PROXY_NAMES: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
];

/// Extra names the git tools forward.
pub const GIT_ENV_NAMES: &[&str] = &["SSH_AUTH_SOCK", "XDG_CONFIG_HOME"];

/// Prefixes that may cross.
pub const SHELL_ENV_ALLOWED_PREFIXES: &[&str] = &["LC_"];

/// Name of the operator escape-hatch variable.
pub const PASSTHROUGH_VAR: &str = "SHELL_EXEC_ENV_PASSTHROUGH";

/// The operator passthrough list. Unset or blank yields an empty list.
pub fn parse_passthrough_names(raw: Option<&str>) -> Vec<String> {
    match raw {
        None | Some("") => Vec::new(),
        Some(raw) => raw
            .split(',')
            .map(sb_js::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildShellEnvResult {
    /// The environment to hand the child process, in the object's key order.
    pub env: Vec<(String, String)>,
    /// Names that were present in the source but withheld.
    pub withheld: Vec<String>,
    /// Names forwarded solely because the operator opted in.
    pub via_passthrough: Vec<String>,
}

/// The child environment from `source` under default deny. `source` is a JavaScript object's
/// entries in the order they were set; `None` is a value of `undefined`.
pub fn build_shell_env(
    source: &[(String, Option<String>)],
    also_allow: &[&str],
) -> BuildShellEnvResult {
    let raw = source
        .iter()
        .find(|(key, _)| key == PASSTHROUGH_VAR)
        .and_then(|(_, value)| value.as_deref());
    let extra: HashSet<String> = parse_passthrough_names(raw).into_iter().collect();
    let mut result = BuildShellEnvResult::default();

    for (key, value) in crate::host::object_order(source) {
        let Some(value) = value else { continue };
        // The escape-hatch variable itself is control data, not build input.
        if key == PASSTHROUGH_VAR {
            continue;
        }

        let allowed = SHELL_ENV_ALLOWLIST.contains(&key.as_str())
            || also_allow.contains(&key.as_str())
            || SHELL_ENV_ALLOWED_PREFIXES
                .iter()
                .any(|p| key.starts_with(p));

        if !allowed && !extra.contains(key) {
            result.withheld.push(key.clone());
            continue;
        }
        // Assigning a string to `__proto__` of an object adds no property.
        if key != "__proto__" {
            result.env.push((key.clone(), value.clone()));
        }
        if !allowed {
            result.via_passthrough.push(key.clone());
        }
    }

    // Deterministic, uncolored output regardless of what the parent had set.
    match result.env.iter_mut().find(|(key, _)| key == "FORCE_COLOR") {
        Some((_, value)) => "0".clone_into(value),
        None => result.env.push(("FORCE_COLOR".to_owned(), "0".to_owned())),
    }

    result
}
