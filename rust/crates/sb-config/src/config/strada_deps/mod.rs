//! `config/strada-deps.ts`: whether a Unity project has the Strada packages, how they are
//! installed into it, and the supported project matrix.

mod detect;
mod install;
mod manifest;
pub mod matrix;
mod mcp;

pub use detect::{check_strada_deps, describe_framework_checkout, describe_framework_install};
pub use install::{
    Installer, InstallerInvocation, StradaPackage, install_strada_dep,
    install_strada_mcp_submodule, installer_invocation,
};
pub use matrix::report::{evaluate_project_support, format_project_matrix};
pub use matrix::rows::{
    UnityProjectVersionRead, UnityVersionParts, compare_unity_versions, parse_unity_version,
    read_unity_project_version,
};
pub use matrix::spec::*;
pub use mcp::{
    McpRecommendation, StradaMcpLoadTrust, assess_strada_mcp_load_trust, build_mcp_recommendation,
    detect_strada_mcp,
};

use std::path::PathBuf;

use sb_js::json::{Object, Value};
use sb_js::{JsString, path, trim};
use sb_log::runtime_paths::{self, Env, Platform};

use crate::config::config_types::defaults::{
    DEFAULT_STRADA_CORE_REPO_URL, DEFAULT_STRADA_MCP_REPO_URL, DEFAULT_STRADA_MODULES_REPO_URL,
};
use crate::config::config_types::types::strada::StradaDependencyConfig;

/// What `strada-deps.ts` takes from its process.
#[derive(Clone, Debug)]
pub struct DepsHost {
    /// `process.env`: `STRADA_INSTALL_ROOT`, and what `git`, `npm` and `which` are run with.
    pub env: Env,
    pub cwd: String,
    /// The install of this program, where `STRADA_INSTALL_ROOT` names none.
    pub install_root: String,
    pub platform: Platform,
}

impl DepsHost {
    /// This process. `env` is its environment with the `.env` laid under it.
    pub fn process(env: Env) -> Self {
        let cwd = runtime_paths::safe_current_working_directory(&runtime_paths::home_dir());
        let program = std::env::current_exe()
            .ok()
            .and_then(|exe| Some(exe.parent()?.to_string_lossy().into_owned()))
            .unwrap_or_else(|| cwd.clone());
        DepsHost {
            env,
            cwd,
            install_root: runtime_paths::resolve_install_root(&program),
            platform: Platform::current(),
        }
    }

    /// `defaultInstallRoot()`.
    pub(crate) fn default_install_root(&self) -> String {
        self.env
            .get("STRADA_INSTALL_ROOT")
            .map(|v| trim(v))
            .filter(|v| !v.is_empty())
            .unwrap_or(&self.install_root)
            .to_owned()
    }

    /// `p` as the system takes it from this working directory. The empty path stays empty,
    /// which nothing is at.
    pub(crate) fn fs(&self, p: &str) -> PathBuf {
        if p.is_empty() || path::is_absolute(p) {
            PathBuf::from(p)
        } else {
            PathBuf::from(&self.cwd).join(p)
        }
    }

    pub(crate) fn exists(&self, p: &str) -> bool {
        std::fs::metadata(self.fs(p)).is_ok()
    }

    pub(crate) fn resolve(&self, parts: &[&str]) -> String {
        path::resolve(parts, || self.cwd.clone())
    }
}

/// `Partial<StradaDependencyConfig>`: the members this module reads.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StradaDependencyOverrides {
    pub core_repo_url: Option<String>,
    pub modules_repo_url: Option<String>,
    pub mcp_repo_url: Option<String>,
    pub mcp_path: Option<String>,
    pub mcp_allow_project_local: Option<bool>,
    pub core_path: Option<String>,
    pub modules_path: Option<String>,
}

impl From<&StradaDependencyConfig> for StradaDependencyOverrides {
    fn from(config: &StradaDependencyConfig) -> Self {
        StradaDependencyOverrides {
            core_repo_url: Some(config.core_repo_url.clone()),
            modules_repo_url: Some(config.modules_repo_url.clone()),
            mcp_repo_url: Some(config.mcp_repo_url.clone()),
            mcp_path: config.mcp_path.clone(),
            mcp_allow_project_local: config.mcp_allow_project_local,
            core_path: config.core_path.clone(),
            modules_path: config.modules_path.clone(),
        }
    }
}

/// `resolveStradaDependencyConfig`.
pub(crate) struct Resolved {
    core_repo_url: String,
    modules_repo_url: String,
    mcp_repo_url: String,
    mcp_path: Option<String>,
    core_path: Option<String>,
    modules_path: Option<String>,
    allow_project_local: bool,
}

impl Resolved {
    fn new(config: Option<&StradaDependencyOverrides>) -> Self {
        let empty = StradaDependencyOverrides::default();
        let config = config.unwrap_or(&empty);
        let url = |given: &Option<String>, default: &str| {
            given.clone().unwrap_or_else(|| default.to_owned())
        };
        let trimmed = |given: &Option<String>| {
            given
                .as_deref()
                .map(trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
        };
        Resolved {
            core_repo_url: url(&config.core_repo_url, DEFAULT_STRADA_CORE_REPO_URL),
            modules_repo_url: url(&config.modules_repo_url, DEFAULT_STRADA_MODULES_REPO_URL),
            mcp_repo_url: url(&config.mcp_repo_url, DEFAULT_STRADA_MCP_REPO_URL),
            mcp_path: trimmed(&config.mcp_path),
            core_path: trimmed(&config.core_path),
            modules_path: trimmed(&config.modules_path),
            allow_project_local: config.mcp_allow_project_local == Some(true),
        }
    }

    /// The resolved configuration as the trust gate is given it.
    fn overrides(&self) -> StradaDependencyOverrides {
        StradaDependencyOverrides {
            mcp_allow_project_local: self.allow_project_local.then_some(true),
            ..StradaDependencyOverrides::default()
        }
    }
}

macro_rules! words {
    ($(#[$meta:meta])* $name:ident { $($variant:ident => $word:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            pub fn as_str(self) -> &'static str {
                match self {
                    $($name::$variant => $word),+
                }
            }
        }
    };
}
pub(crate) use words;

words!(StradaDepInstallSource {
    PackageDirectory => "package-directory",
    Manifest => "manifest",
    ProjectLocal => "project-local",
    ConfiguredPath => "configured-path",
    SiblingCheckout => "sibling-checkout",
    GlobalInstall => "global-install",
});

words!(McpInstallTarget { Assets => "assets", Packages => "packages" });

#[derive(Clone, Debug, PartialEq)]
pub struct StradaFrameworkCheckout {
    pub path: String,
    /// `configured-path` or `sibling-checkout`.
    pub source: StradaDepInstallSource,
    /// `version` of its `package.json`, whatever JSON it is; `null` when there is none.
    pub version: Value,
    /// Short HEAD commit; `None` when the folder is not a git checkout.
    pub commit: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct McpRefusal {
    pub path: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StradaMcpInstall {
    pub installed: bool,
    pub path: Option<String>,
    pub version: Value,
    pub source: Option<StradaDepInstallSource>,
    /// A copy found first and refused by the trust gate, which this one replaced.
    pub refused: Option<McpRefusal>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StradaMcpInstallPlan {
    pub target: McpInstallTarget,
    pub submodule_path: String,
    pub unity_package_path: String,
    pub manifest_path: String,
    pub manifest_dependency: &'static str,
    pub npm_install_ran: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StradaDepsStatus {
    pub core_installed: bool,
    pub core_path: Option<JsString>,
    pub core_version: Value,
    pub core_source: Option<StradaDepInstallSource>,
    pub modules_installed: bool,
    pub modules_path: Option<JsString>,
    pub modules_version: Value,
    pub modules_source: Option<StradaDepInstallSource>,
    /// A reference to a package that is not one Unity can load, and where.
    pub core_incomplete: Option<JsString>,
    pub modules_incomplete: Option<JsString>,
    /// A package under `Packages/Submodules` that the manifest does not reference.
    pub core_unreferenced: Option<String>,
    pub modules_unreferenced: Option<String>,
    pub core_checkout: Option<StradaFrameworkCheckout>,
    pub modules_checkout: Option<StradaFrameworkCheckout>,
    pub mcp_installed: bool,
    pub mcp_path: Option<String>,
    pub mcp_version: Value,
    pub mcp_source: Option<StradaDepInstallSource>,
    pub mcp_refused: Option<McpRefusal>,
    pub warnings: Vec<JsString>,
    /// `Packages/` was there to look in. Without it the original's object has no
    /// `*Incomplete` and `*Unreferenced` members.
    pub packages_found: bool,
}

impl Default for StradaDepsStatus {
    /// Nothing found and nothing said.
    fn default() -> Self {
        StradaDepsStatus {
            core_installed: false,
            core_path: None,
            core_version: Value::Null,
            core_source: None,
            modules_installed: false,
            modules_path: None,
            modules_version: Value::Null,
            modules_source: None,
            core_incomplete: None,
            modules_incomplete: None,
            core_unreferenced: None,
            modules_unreferenced: None,
            core_checkout: None,
            modules_checkout: None,
            mcp_installed: false,
            mcp_path: None,
            mcp_version: Value::Null,
            mcp_source: None,
            mcp_refused: None,
            warnings: Vec::new(),
            packages_found: false,
        }
    }
}

fn or_null<T: Into<Value>>(value: Option<T>) -> Value {
    value.map_or(Value::Null, Into::into)
}

fn record<const N: usize>(members: [(&str, Value); N]) -> Value {
    let mut out = Object::new();
    for (name, value) in members {
        out.insert(name, value);
    }
    Value::Object(out)
}

impl StradaFrameworkCheckout {
    pub fn to_value(&self) -> Value {
        record([
            ("path", self.path.as_str().into()),
            ("source", self.source.as_str().into()),
            ("version", self.version.clone()),
            ("commit", or_null(self.commit.as_deref())),
        ])
    }
}

impl McpRefusal {
    fn to_value(&self) -> Value {
        record([
            ("path", self.path.as_str().into()),
            ("reason", self.reason.as_str().into()),
        ])
    }
}

impl StradaMcpInstall {
    /// The object as the original returns it.
    pub fn to_value(&self) -> Value {
        let mut out = Object::new();
        out.insert("installed", Value::Bool(self.installed));
        out.insert("path", or_null(self.path.as_deref()));
        out.insert("version", self.version.clone());
        out.insert("source", or_null(self.source.map(|s| s.as_str())));
        if let Some(refused) = &self.refused {
            out.insert("refused", refused.to_value());
        }
        Value::Object(out)
    }
}

impl StradaDepsStatus {
    /// The object as the original returns it, members in its order.
    pub fn to_value(&self) -> Value {
        let text = |t: &Option<JsString>| or_null(t.clone().map(Value::from));
        let source = |s: Option<StradaDepInstallSource>| or_null(s.map(|s| s.as_str()));
        let checkout = |c: &Option<StradaFrameworkCheckout>| {
            c.as_ref()
                .map_or(Value::Null, StradaFrameworkCheckout::to_value)
        };
        let mut out = Object::new();
        out.insert("coreInstalled", Value::Bool(self.core_installed));
        out.insert("corePath", text(&self.core_path));
        out.insert("coreVersion", self.core_version.clone());
        out.insert("coreSource", source(self.core_source));
        if self.packages_found {
            out.insert("coreIncomplete", text(&self.core_incomplete));
        }
        out.insert("modulesInstalled", Value::Bool(self.modules_installed));
        out.insert("modulesPath", text(&self.modules_path));
        out.insert("modulesVersion", self.modules_version.clone());
        out.insert("modulesSource", source(self.modules_source));
        if self.packages_found {
            out.insert("modulesIncomplete", text(&self.modules_incomplete));
            out.insert(
                "coreUnreferenced",
                or_null(self.core_unreferenced.as_deref()),
            );
            out.insert(
                "modulesUnreferenced",
                or_null(self.modules_unreferenced.as_deref()),
            );
        }
        out.insert("coreCheckout", checkout(&self.core_checkout));
        out.insert("modulesCheckout", checkout(&self.modules_checkout));
        out.insert("mcpInstalled", Value::Bool(self.mcp_installed));
        out.insert("mcpPath", or_null(self.mcp_path.as_deref()));
        out.insert("mcpVersion", self.mcp_version.clone());
        out.insert("mcpSource", source(self.mcp_source));
        out.insert(
            "mcpRefused",
            self.mcp_refused
                .as_ref()
                .map_or(Value::Null, McpRefusal::to_value),
        );
        let warnings = self.warnings.iter().cloned().map(Value::from).collect();
        out.insert("warnings", Value::Array(warnings));
        Value::Object(out)
    }
}
