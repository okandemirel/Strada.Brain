//! What the original reaches by `import` and through the process.

use std::rc::Rc;

use sb_browser::agents::tools::browser_automation::BrowserToolDeps;
use sb_config::config::config_types::Config;
use sb_config::config::strada_deps::DepsHost;
use sb_contracts::{AppError, LocalFuture};
use sb_extensions::skills::World;
use sb_nodehost::agents::plugins::plugin_loader::PluginHost;
use sb_nodehost::core::strada_mcp_tool_loader::{
    LoadError, McpThrown, RuntimeConfig, StradaMcpRuntime, StradaMcpRuntimeStatus, StradaModules,
    load_installed_strada_mcp_runtime,
};
use sb_speech::agents::tools::speech_to_text::SpeechNet;

/// `loadInstalledStradaMcpRuntime(config)`.
pub type StradaMcpLoad =
    Rc<dyn Fn(&Config) -> LocalFuture<'static, Result<Option<Rc<StradaMcpRuntime>>, LoadError>>>;

/// The loader of the product: detection through `deps`, the modules through `modules`.
pub fn strada_mcp_load(deps: DepsHost, modules: Rc<dyn StradaModules>) -> StradaMcpLoad {
    let deps = Rc::new(deps);
    Rc::new(move |config: &Config| {
        let deps = deps.clone();
        let modules = modules.clone();
        let config = RuntimeConfig {
            strada: config.strada.clone(),
            unity_project_path: config.unity_project_path.clone(),
            read_only_mode: config.security.read_only_mode,
            log_level: config.log_level.as_str().to_owned(),
        };
        Box::pin(
            async move { load_installed_strada_mcp_runtime(&deps, config, modules, None).await },
        )
    })
}

/// What the registry calls on a loaded runtime after its registration.
pub trait McpRuntimeHandle {
    fn get_status(&self) -> Result<StradaMcpRuntimeStatus, McpThrown>;
    fn try_lazy_reconnect(
        self: Rc<Self>,
        asked: bool,
    ) -> LocalFuture<'static, Result<bool, McpThrown>>;
    fn shutdown(&self) -> Result<(), McpThrown>;
}

impl McpRuntimeHandle for StradaMcpRuntime {
    fn get_status(&self) -> Result<StradaMcpRuntimeStatus, McpThrown> {
        StradaMcpRuntime::get_status(self)
    }

    fn try_lazy_reconnect(
        self: Rc<Self>,
        asked: bool,
    ) -> LocalFuture<'static, Result<bool, McpThrown>> {
        Box::pin(StradaMcpRuntime::try_lazy_reconnect(self, asked))
    }

    fn shutdown(&self) -> Result<(), McpThrown> {
        StradaMcpRuntime::shutdown(self)
    }
}

/// The collaborators of one registry.
#[derive(Clone)]
pub struct ToolHost {
    /// `import()` of a plugin entry.
    pub plugins: Rc<dyn PluginHost>,
    pub strada_mcp: StradaMcpLoad,
    /// `import("../agents/tools/browser-automation.js")`: what that module reaches by import.
    pub browser: Rc<dyn Fn() -> Result<BrowserToolDeps, AppError>>,
    /// `import("../agents/tools/speech-to-text.js")`.
    pub speech: Rc<dyn Fn() -> Result<SpeechNet, AppError>>,
    /// The process and the machine, as `create_skill` reaches them.
    pub create_skill: Rc<dyn Fn() -> World>,
    /// `process.env["OPENAI_API_KEY"]`.
    pub openai_api_key: Rc<dyn Fn() -> Option<String>>,
    /// Whether `dotnet --version` runs: [`super::is_dotnet_cli_available`] in the product.
    pub dotnet_available: Rc<dyn Fn() -> bool>,
}
