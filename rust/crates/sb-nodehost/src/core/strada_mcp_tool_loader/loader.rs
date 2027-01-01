//! `loadInstalledStradaMcpRuntime`: which copy of Strada.MCP may be loaded, and loading it. The
//! import and `bootstrap` happen in the Node helper, behind [`StradaModules`].

use std::rc::Rc;

use sb_config::config::config_types::types::strada::StradaDependencyConfig;
use sb_config::config::strada_deps::{
    DepsHost, StradaDependencyOverrides, StradaDepsCheckOptions, StradaMcpInstall,
    assess_strada_mcp_load_trust, detect_strada_mcp,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::path::join;
use sb_rt::{Task, start};

use super::bridge::{BootstrapParts, StradaMcpRuntime};
use super::types::{BridgeManager, EditorRouter, McpThrown};

const STRADA_MCP_PACKAGE_NAME: &str = "strada-mcp";

/// What of the configuration this module reads.
#[derive(Clone, Debug)]
pub struct RuntimeConfig {
    pub strada: StradaDependencyConfig,
    pub unity_project_path: String,
    pub read_only_mode: bool,
    pub log_level: String,
}

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("Refusing to load Strada.MCP from untrusted path: {0}")]
    UntrustedPackage(String),
    /// `StradaMcpUntrustedError`: the install was found but the operator has not trusted its
    /// location.
    #[error("{0}")]
    Untrusted(String),
    #[error(transparent)]
    Thrown(#[from] McpThrown),
}

/// The modules of one install, loaded.
pub trait ImportedStradaMcp {
    /// `bootstrap(...)` with the config object, and the two filters of its result. Gives the
    /// parts, without the context defaults.
    fn bootstrap(&self, config: &Object) -> Result<Bootstrapped, McpThrown>;
    /// The editor router where the install has one, else the bridge manager, built with the
    /// normalized `toolContext`.
    fn build(&self, router_options: &Object, manager_config: &Object) -> Result<Built, McpThrown>;
}

pub struct Bootstrapped {
    pub parts: BootstrapParts,
    /// `result.toolContext`, its members as the bootstrap left them.
    pub tool_context: Object,
}

#[derive(Default)]
pub struct Built {
    pub router: Option<Rc<dyn EditorRouter>>,
    pub bridge_manager: Option<Rc<dyn BridgeManager>>,
}

/// The four imports of one install.
pub trait StradaModules {
    fn import(&self, install_path: &str) -> Task<Result<Rc<dyn ImportedStradaMcp>, McpThrown>>;
}

/// `join(pkgRoot, "src", ...)` and `join(pkgRoot, "dist", ...)`.
pub fn module_candidates(package_root: &str, relative: &str) -> [String; 2] {
    let ts = relative
        .strip_suffix(".js")
        .map_or_else(|| relative.to_owned(), |stem| format!("{stem}.ts"));
    let js = relative
        .strip_suffix(".ts")
        .map_or_else(|| relative.to_owned(), |stem| format!("{stem}.js"));
    [
        join(&[package_root, "src", &ts]),
        join(&[package_root, "dist", &js]),
    ]
}

fn is_trusted_package_root(package_root: &str) -> bool {
    let manifest = join(&[package_root, "package.json"]);
    let Ok(bytes) = std::fs::read(sb_log::node_fs::named(&manifest)) else {
        return false;
    };
    let text = String::from_utf8_lossy(&bytes);
    let Ok(parsed) = sb_js::json::parse(&text) else {
        return false;
    };
    matches!(
        &parsed,
        Value::Object(parsed)
            if matches!(parsed.get("name"), Some(Value::String(name)) if name == &JsString::from(STRADA_MCP_PACKAGE_NAME))
    )
}

fn optional(object: &mut Object, key: &str, value: Option<&str>) {
    if let Some(value) = value {
        object.insert(key, value);
    }
}

fn bootstrap_config(config: &RuntimeConfig) -> Object {
    let strada = &config.strada;
    let mut out = Object::new();
    out.insert("unityProjectPath", config.unity_project_path.as_str());
    out.insert("readOnly", config.read_only_mode);
    out.insert("allowedPaths", config.unity_project_path.as_str());
    out.insert("scriptExecuteEnabled", strada.script_execute_enabled);
    out.insert("reflectionInvokeEnabled", strada.reflection_invoke_enabled);
    out.insert("unityBridgePort", strada.unity_bridge_port);
    out.insert("unityBridgeAutoConnect", strada.unity_bridge_auto_connect);
    out.insert("unityBridgeTimeout", strada.unity_bridge_timeout);
    optional(
        &mut out,
        "unityEditorPath",
        strada.unity_editor_path.as_deref(),
    );
    out.insert("logLevel", config.log_level.as_str());
    out
}

fn manager_config(config: &RuntimeConfig) -> Object {
    let mut out = Object::new();
    out.insert("unityBridgePort", config.strada.unity_bridge_port);
    out.insert(
        "unityBridgeAutoConnect",
        config.strada.unity_bridge_auto_connect,
    );
    out.insert("unityBridgeTimeout", config.strada.unity_bridge_timeout);
    out.insert("logLevel", config.log_level.as_str());
    out
}

/// The `toolContext` with the defaults of `normalizeBootstrapResult`.
fn normalize_context(given: &Object, config: &RuntimeConfig) -> Object {
    let mut out = Object::new();
    let mut put = |key: &str, fallback: Value| {
        let value = match given.get(key) {
            None | Some(Value::Undefined | Value::Null) => fallback,
            Some(value) => value.clone(),
        };
        out.insert(key, value);
    };
    let project = Value::from(config.unity_project_path.as_str());
    put("projectPath", project.clone());
    put("workingDirectory", project.clone());
    put("readOnly", config.read_only_mode.into());
    put("unityBridgeConnected", false.into());
    put("allowedPaths", Value::from(vec![project]));
    out
}

fn router_options(config: &RuntimeConfig, tool_context: &Object) -> Object {
    let strada = &config.strada;
    let mut out = Object::new();
    out.insert("projectPath", config.unity_project_path.as_str());
    out.insert("preferredPort", strada.unity_bridge_port);
    out.insert("preferredInstanceId", Value::Undefined);
    out.insert("discoveryEnabled", true);
    out.insert("staleAfterMs", 20_000.0);
    out.insert("autoConnect", strada.unity_bridge_auto_connect);
    out.insert("timeoutMs", strada.unity_bridge_timeout);
    out.insert("logLevel", config.log_level.as_str());
    out.insert("toolContext", tool_context.clone());
    out
}

fn allowed_paths(tool_context: &Object) -> Option<Vec<String>> {
    match tool_context.get("allowedPaths") {
        Some(Value::Array(items)) => Some(
            items
                .iter()
                .filter_map(|v| v.as_str().map(JsString::to_string_lossy))
                .collect(),
        ),
        _ => None,
    }
}

/// The install to load, or `None` where there is none.
pub fn find_install(
    host: &DepsHost,
    config: &RuntimeConfig,
    options: Option<&StradaDepsCheckOptions>,
) -> Result<Option<StradaMcpInstall>, LoadError> {
    let overrides = StradaDependencyOverrides::from(&config.strada);
    let project = Some(config.unity_project_path.as_str());
    let install = detect_strada_mcp(host, Some(&overrides), project, options);
    let Some(path) = install.path.as_deref().filter(|p| !p.is_empty()) else {
        return Ok(None);
    };
    if !install.installed {
        return Ok(None);
    }
    if !is_trusted_package_root(path) {
        return Err(LoadError::UntrustedPackage(path.to_owned()));
    }
    // A package.json name is no trust decision.
    let trust = assess_strada_mcp_load_trust(host, path, project, Some(&overrides));
    if !trust.trusted {
        return Err(LoadError::Untrusted(trust.reason.unwrap_or_else(|| {
            format!("Refusing to load Strada.MCP from {path}")
        })));
    }
    Ok(Some(install))
}

pub async fn load_installed_strada_mcp_runtime(
    host: &DepsHost,
    config: RuntimeConfig,
    modules: Rc<dyn StradaModules>,
    options: Option<StradaDepsCheckOptions>,
) -> Result<Option<Rc<StradaMcpRuntime>>, LoadError> {
    let Some(install) = find_install(host, &config, options.as_ref())? else {
        return Ok(None);
    };
    let path = install.path.clone().unwrap_or_default();
    let imported = modules.import(&path).await?;
    let Bootstrapped {
        mut parts,
        tool_context,
    } = imported.bootstrap(&bootstrap_config(&config))?;
    let tool_context = normalize_context(&tool_context, &config);
    parts.allowed_paths = allowed_paths(&tool_context);
    let built = imported.build(
        &router_options(&config, &tool_context),
        &manager_config(&config),
    )?;
    let runtime =
        StradaMcpRuntime::new(config, install, parts, built.router, built.bridge_manager)?;
    start(runtime.clone().start()).await?;
    Ok(Some(runtime))
}
