//! `vault/framework-vault-targets.ts`.

use std::collections::BTreeSet;
use std::rc::Rc;

use sb_config::config::strada_deps::{StradaDepsStatus, StradaFrameworkCheckout};
use sb_js::JsString;

/// Which vault-relative paths a vault indexes.
pub type IncludePath = Rc<dyn Fn(&str) -> bool>;

/// `installed`: the copy the project compiles against. `available`: an upstream checkout beside
/// the install.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameworkTargetState {
    Installed,
    Available,
}

impl FrameworkTargetState {
    pub fn as_str(self) -> &'static str {
        match self {
            FrameworkTargetState::Installed => "installed",
            FrameworkTargetState::Available => "available",
        }
    }
}

#[derive(Clone)]
pub struct FrameworkVaultTarget {
    pub name: String,
    pub root_path: String,
    /// Absent for this system's own source.
    pub state: Option<FrameworkTargetState>,
    /// Absent: the whole root is indexed.
    pub include_path: Option<IncludePath>,
}

/// Where a Unity package keeps what it is.
const FRAMEWORK_SOURCE_DIRS: [&str; 3] = ["runtime", "editor", "documentation~"];
/// Never the framework at the package root.
const FRAMEWORK_EXCLUDED_ROOT_DIRS: [&str; 7] = [
    "dist",
    "securityreports",
    "notes",
    "docs",
    "analysis",
    "plans",
    "reports",
];
/// Test assemblies, at any depth.
const FRAMEWORK_TEST_DIRS: [&str; 1] = ["tests"];

/// The scope of a framework vault, judged per path segment. A README is kept anywhere outside
/// an excluded folder.
pub fn framework_vault_scope(extra_source_dirs: &[&str]) -> IncludePath {
    let sources: BTreeSet<String> = FRAMEWORK_SOURCE_DIRS
        .iter()
        .map(|d| (*d).to_owned())
        .chain(extra_source_dirs.iter().map(|d| sb_js::to_lower_case(d)))
        .collect();
    Rc::new(move |rel_path| {
        let normalized = rel_path.replace('\\', "/");
        let mut segments: Vec<&str> = normalized
            .split('/')
            .filter(|s| !s.is_empty() && *s != ".")
            .collect();
        let Some(file) = segments.pop().map(sb_js::to_lower_case) else {
            return false;
        };
        let dirs: Vec<String> = segments.iter().map(|s| sb_js::to_lower_case(s)).collect();
        if dirs
            .first()
            .is_some_and(|d| FRAMEWORK_EXCLUDED_ROOT_DIRS.contains(&d.as_str()))
        {
            return false;
        }
        if dirs
            .iter()
            .any(|d| FRAMEWORK_TEST_DIRS.contains(&d.as_str()))
        {
            return false;
        }
        file == "readme.md" || dirs.iter().any(|d| sources.contains(d))
    })
}

fn text(value: Option<&JsString>) -> Option<String> {
    value.map(JsString::to_string_lossy)
}

/// The codebases this system is supposed to have mastered. Reads nothing from disk.
pub fn framework_vault_targets(
    deps: Option<&StradaDepsStatus>,
    brain_root: Option<&str>,
) -> Vec<FrameworkVaultTarget> {
    use FrameworkTargetState::{Available, Installed};
    let framework_scope = framework_vault_scope(&[]);
    // Strada.MCP's framework is its TypeScript source as much as its Unity package.
    let mcp_scope = framework_vault_scope(&["src"]);
    let installed_or_available =
        |installed: bool, path: Option<String>, checkout: Option<&StradaFrameworkCheckout>| {
            match path.filter(|p| installed && !p.is_empty()) {
                Some(path) => (Some(path), Some(Installed)),
                None => (checkout.map(|c| c.path.clone()), Some(Available)),
            }
        };

    let (core_path, core_state) = installed_or_available(
        deps.is_some_and(|d| d.core_installed),
        text(deps.and_then(|d| d.core_path.as_ref())),
        deps.and_then(|d| d.core_checkout.as_ref()),
    );
    let (modules_path, modules_state) = installed_or_available(
        deps.is_some_and(|d| d.modules_installed),
        text(deps.and_then(|d| d.modules_path.as_ref())),
        deps.and_then(|d| d.modules_checkout.as_ref()),
    );
    let mcp_path = deps
        .filter(|d| d.mcp_installed)
        .and_then(|d| d.mcp_path.clone());

    let candidates = [
        ("Strada.Brain", brain_root.map(str::to_owned), None, None),
        (
            "Strada.Core",
            core_path,
            core_state,
            Some(framework_scope.clone()),
        ),
        (
            "Strada.Modules",
            modules_path,
            modules_state,
            Some(framework_scope),
        ),
        ("Strada.MCP", mcp_path, Some(Installed), Some(mcp_scope)),
    ];

    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for (name, path, state, include_path) in candidates {
        let Some(path) = path else { continue };
        let trimmed = sb_js::trim(&path);
        if trimmed.is_empty() {
            continue;
        }
        // A submodule copy and its standalone repo can resolve to the same folder.
        let key = trimmed.trim_end_matches('/').to_owned();
        if !seen.insert(key.clone()) {
            continue;
        }
        out.push(FrameworkVaultTarget {
            name: name.to_owned(),
            root_path: key,
            state,
            include_path,
        });
    }
    out
}
