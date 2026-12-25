//! Where Strada.MCP is, and whether this process may load it.

use std::process::Stdio;

use sb_js::json::Value;
use sb_js::{DepthGuard, JsError, JsString, path, template_string, trim};

use super::detect::exec_file_sync;
use super::manifest::{has_name, read_package_metadata, version_of};
use super::matrix::spec::StradaDepsCheckOptions;
use super::{
    DepsHost, McpRefusal, Resolved, StradaDepInstallSource, StradaDependencyOverrides,
    StradaDepsStatus, StradaMcpInstall,
};
use crate::config::config::realpath_sync;
use sb_rt::common::path_containment::{NATIVE, is_at_or_inside};

const STRADA_MCP_PACKAGE_NAME: &str = "strada-mcp";
/// How deep arrays in a `version` are joined; V8 has the stack for more.
const VERSION_DEPTH: usize = 1000;

/// `packages` then `assets` submodule targets, then the two embedded places.
const MCP_PROJECT_LOCAL_CANDIDATES: [&str; 4] = [
    "Packages/Submodules/Strada.MCP",
    "Assets/Strada.MCP",
    "Packages/Strada.MCP",
    "Assets/Strada.MCP",
];

const MCP_FEATURE_LIST: [&str; 6] = [
    "Live Unity console reading and error analysis",
    "Unity editor command execution and menu actions",
    "Scene, prefab, GameObject, and component operations",
    "Project, player, quality, build settings, and editor preferences control",
    "Unity Package Manager operations across registry, git, local, and supported asset imports",
    "Multi-platform Unity builds for Android, iOS, WebGL, and standalone targets",
];

#[derive(Clone, Debug, PartialEq)]
pub struct StradaMcpLoadTrust {
    pub trusted: bool,
    /// Why it was refused and how the operator opts in; set when not trusted.
    pub reason: Option<String>,
}

/// Whether this process may import the Strada.MCP at `install_path` into itself: a copy inside
/// the Unity project loads only when the operator said so.
pub fn assess_strada_mcp_load_trust(
    host: &DepsHost,
    install_path: &str,
    unity_project_path: Option<&str>,
    config: Option<&StradaDependencyOverrides>,
) -> StradaMcpLoadTrust {
    let trusted = StradaMcpLoadTrust {
        trusted: true,
        reason: None,
    };
    let project = unity_project_path.filter(|p| !trim(p).is_empty());
    let Some(project) =
        project.filter(|_| config.and_then(|c| c.mcp_allow_project_local) != Some(true))
    else {
        return trusted;
    };
    // Where a path really lives, so a link is judged by its target.
    let canonical =
        |target: &str| realpath_sync(target, &host.cwd).unwrap_or_else(|_| host.resolve(&[target]));
    if !is_at_or_inside(&canonical(project), &canonical(install_path), &NATIVE) {
        return trusted;
    }
    StradaMcpLoadTrust {
        trusted: false,
        reason: Some(format!(
            "Strada.MCP at {install_path} is inside the Unity project, which the agent can \
             modify, so it was not loaded into the Brain process. Set \
             STRADA_MCP_ALLOW_PROJECT_LOCAL=true to trust this copy, or point STRADA_MCP_PATH at \
             a Strada.MCP checkout outside the project."
        )),
    }
}

pub(super) fn read_strada_mcp_install(
    host: &DepsHost,
    candidate: &str,
    source: Option<StradaDepInstallSource>,
) -> Option<StradaMcpInstall> {
    let metadata = read_package_metadata(host, &path::join(&[candidate, "package.json"]))
        .filter(|m| has_name(m, STRADA_MCP_PACKAGE_NAME))?;
    Some(StradaMcpInstall {
        installed: true,
        path: Some(candidate.to_owned()),
        version: version_of(&metadata),
        source,
        refused: None,
    })
}

fn read_global_install(host: &DepsHost) -> Option<StradaMcpInstall> {
    let out = exec_file_sync(host, "which", &["strada-mcp"], None, Stdio::inherit())?;
    let which = trim(&out).replace(['\r', '\n'], "");
    if which.is_empty() {
        return None;
    }
    let found = path::join(&[
        &path::dirname(&which),
        "..",
        "lib",
        "node_modules",
        "strada-mcp",
    ]);
    read_strada_mcp_install(host, &found, Some(StradaDepInstallSource::GlobalInstall))
}

/// The configured path, a copy inside the project, the sibling of this install, then the global
/// npm install. The first the trust gate lets the loader import wins; with no trusted copy
/// anywhere the refused one is returned.
pub(super) fn detect(
    host: &DepsHost,
    resolved: &Resolved,
    unity_project_path: Option<&str>,
    install_root: &str,
) -> StradaMcpInstall {
    use StradaDepInstallSource::{ConfiguredPath, ProjectLocal, SiblingCheckout};
    let project = unity_project_path.filter(|p| !p.is_empty());
    let configured = || {
        let found = resolved.mcp_path.as_deref()?;
        read_strada_mcp_install(host, found, Some(ConfiguredPath))
    };
    let project_local = || {
        let project = project?;
        MCP_PROJECT_LOCAL_CANDIDATES.iter().find_map(|relative| {
            let candidate = path::join(&[project, relative]);
            read_strada_mcp_install(host, &candidate, Some(ProjectLocal))
        })
    };
    let sibling = || {
        let found = path::join(&[install_root, "..", "Strada.MCP"]);
        read_strada_mcp_install(host, &found, Some(SiblingCheckout))
    };
    let global = || read_global_install(host);
    let candidates: [&dyn Fn() -> Option<StradaMcpInstall>; 4] =
        [&configured, &project_local, &sibling, &global];

    let gate = resolved.overrides();
    let mut first_refused: Option<(StradaMcpInstall, String)> = None;
    for candidate in candidates {
        let Some(mut install) = candidate() else {
            continue;
        };
        let Some(found) = install.path.clone() else {
            continue;
        };
        let trust = assess_strada_mcp_load_trust(host, &found, unity_project_path, Some(&gate));
        if trust.trusted {
            install.refused = first_refused.map(|(refused, reason)| McpRefusal {
                path: refused.path.unwrap_or_default(),
                reason,
            });
            return install;
        }
        first_refused.get_or_insert((install, trust.reason.unwrap_or_default()));
    }
    first_refused.map_or(
        StradaMcpInstall {
            installed: false,
            path: None,
            version: Value::Null,
            source: None,
            refused: None,
        },
        |(install, _)| install,
    )
}

/// `detectStradaMcp(config, unityProjectPath, options)`.
pub fn detect_strada_mcp(
    host: &DepsHost,
    config: Option<&StradaDependencyOverrides>,
    unity_project_path: Option<&str>,
    options: Option<&StradaDepsCheckOptions>,
) -> StradaMcpInstall {
    let install_root = options
        .and_then(|o| o.install_root.clone())
        .unwrap_or_else(|| host.default_install_root());
    detect(
        host,
        &Resolved::new(config),
        unity_project_path,
        &install_root,
    )
}

/// The `version` as `if (version)` and a template literal read it: `None` where it is falsy.
pub(super) fn version_text(version: &Value) -> Result<Option<JsString>, JsError> {
    Ok(match version {
        Value::Undefined | Value::Null | Value::Bool(false) => None,
        Value::Number(n) if *n == 0.0 || n.is_nan() => None,
        Value::String(s) => (!s.is_empty()).then(|| s.clone()),
        other => Some(template_string(other, &mut DepthGuard::new(VERSION_DEPTH))?.into()),
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct McpRecommendation {
    pub recommended: bool,
    pub reason: JsString,
    pub feature_list: Vec<String>,
    pub discovery_hint: Option<String>,
    pub install_hint: Option<&'static str>,
}

pub fn build_mcp_recommendation(
    status: &StradaDepsStatus,
    config: Option<&StradaDependencyOverrides>,
) -> Result<McpRecommendation, JsError> {
    let configured = config
        .and_then(|c| c.mcp_path.as_deref())
        .filter(|p| !p.is_empty());
    let found = status.mcp_path.as_deref();
    let shown = found.unwrap_or("null");
    let discovery_hint = match configured {
        Some(_) if status.mcp_installed => {
            format!("STRADA_MCP_PATH is set and resolves to {shown}.")
        }
        Some(configured) => format!(
            "STRADA_MCP_PATH is set to {configured}, but that location is not a valid Strada.MCP \
             package root. Brain also auto-detects a sibling ../Strada.MCP checkout when present."
        ),
        None if !status.mcp_installed => "Brain will auto-detect a sibling ../Strada.MCP \
             checkout or honor STRADA_MCP_PATH when provided."
            .to_owned(),
        None if found.is_some_and(|p| p.contains("/Strada.MCP")) => {
            format!("Strada.MCP was auto-detected at {shown}.")
        }
        None => format!("Strada.MCP was detected at {shown}."),
    };
    let (reason, install_hint) = if status.mcp_installed {
        let mut reason = JsString::from("Strada.MCP is installed");
        if let Some(version) = version_text(&status.mcp_version)? {
            reason.push_str(" (v");
            reason.push(&version);
            reason.push_str(")");
        }
        reason.push_str(".");
        (reason, None)
    } else {
        (
            JsString::from(
                "Strada.MCP is not installed. Installing it unlocks the live Unity runtime \
                 surface inside Strada.Brain.",
            ),
            Some(
                "Install Strada.MCP as a git submodule, wire com.strada.mcp into \
                 Packages/manifest.json, and bootstrap the checkout with npm install. A copy \
                 inside the project is loaded into Brain only with \
                 STRADA_MCP_ALLOW_PROJECT_LOCAL=true.",
            ),
        )
    };
    Ok(McpRecommendation {
        recommended: !status.mcp_installed,
        reason,
        feature_list: MCP_FEATURE_LIST.map(str::to_owned).to_vec(),
        discovery_hint: Some(discovery_hint),
        install_hint,
    })
}
