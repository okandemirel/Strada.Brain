//! The registry itself: registration, lookup, dispatch and life cycle.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use sb_config::config::config_types::Config;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::core::tool_registry_types::{ToolCategory, ToolMetadata};
use sb_contracts::traits::{
    ToolCatalog, ToolCatalogRegisterOrUpdateMetadata as PartialToolMetadata,
};
use sb_js::json::{Object, Value};
use sb_js::{JsString, cmp16};
use sb_log::{Meta, MetaValue, get_logger, get_logger_safe};
use sb_nodehost::agents::plugins::plugin_loader::PluginLoader;
use sb_nodehost::core::strada_mcp_tool_loader::{
    LoadError, MetadataMap, RegisteredMetadata, StradaMcpRuntime, ToolRegistryLike, ToolResolver,
    ToolWatcher, register_strada_mcp_tools,
};
use sb_rt::{Task, Thrown, all, detach, set_immediate, start, yield_now};
use sb_security::security::read_only_guard::{ReadOnlyToolTraits, check_read_only_tool_access};

use super::builtin_catalog::ToolRegistryOptions;
use super::host::{McpRuntimeHandle, ToolHost};
use super::policy::{classify_runtime_tool_metadata, empty_metadata};
use super::sources::StradaMcpLoadFailure;

/// What `register` and `initialize` throw.
#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    /// `ValidationError`.
    #[error("Tool '{0}' is already registered")]
    AlreadyRegistered(String),
    #[error(transparent)]
    Thrown(#[from] AppError),
}

impl From<RegistryError> for AppError {
    fn from(error: RegistryError) -> Self {
        match error {
            RegistryError::AlreadyRegistered(_) => AppError {
                name: "ValidationError".to_owned(),
                code: Some("VALIDATION_ERROR".to_owned()),
                ..AppError::new(error.to_string())
            },
            RegistryError::Thrown(error) => error,
        }
    }
}

type MetadataListener = Rc<dyn Fn(&[(String, ToolMetadata)])>;

pub(super) struct Inner {
    /// In the order of the `Map`.
    pub tools: RefCell<Vec<(String, Rc<dyn ITool>)>>,
    /// Shared with the Strada.MCP runtime, which keeps availability in it.
    pub metadata: MetadataMap,
    plugin_loader: Option<PluginLoader>,
    pub mcp_runtime: RefCell<Option<Rc<dyn McpRuntimeHandle>>>,
    pub load_failure: RefCell<Option<StradaMcpLoadFailure>>,
    initialized: Cell<bool>,
    /// READ_ONLY_MODE, fixed by `initialize`.
    read_only_mode: Cell<bool>,
    /// In the order of the `Set`.
    withheld_for_read_only: RefCell<Vec<String>>,
    pub pending: RefCell<Vec<Deferred>>,
    /// Who keeps a copy of what `get` answers: the resolvers handed to Strada.MCP.
    watchers: RefCell<Vec<Weak<dyn ToolWatcher>>>,
    metadata_listeners: RefCell<Vec<MetadataListener>>,
    pub host: ToolHost,
}

/// A deferred registration, and whether anyone has asked how it ended.
#[derive(Clone)]
pub(super) struct Deferred {
    task: Task<Result<(), AppError>>,
    awaited: Rc<Cell<bool>>,
}

/// `ToolRegistry`. Clones share one registry.
#[derive(Clone)]
pub struct ToolRegistry {
    pub(super) inner: Rc<Inner>,
}

fn logger_error(error: impl std::fmt::Display) -> AppError {
    AppError::new(error.to_string())
}

fn meta<const N: usize>(members: [(&'static str, Value); N]) -> Meta {
    members
        .into_iter()
        .map(|(key, value)| (key, MetaValue::Data(value)))
        .collect()
}

fn strings(items: &[String]) -> Value {
    items
        .iter()
        .map(|item| Value::from(item.as_str()))
        .collect::<Vec<_>>()
        .into()
}

impl ToolRegistry {
    /// `new ToolRegistry(pluginDirs)`.
    pub fn new(plugin_dirs: &[&str], host: ToolHost) -> Self {
        let plugin_loader =
            (!plugin_dirs.is_empty()).then(|| PluginLoader::new(plugin_dirs, host.plugins.clone()));
        ToolRegistry {
            inner: Rc::new(Inner {
                tools: RefCell::default(),
                metadata: MetadataMap::default(),
                plugin_loader,
                mcp_runtime: RefCell::default(),
                load_failure: RefCell::default(),
                initialized: Cell::new(false),
                read_only_mode: Cell::new(false),
                withheld_for_read_only: RefCell::default(),
                pending: RefCell::default(),
                watchers: RefCell::default(),
                metadata_listeners: RefCell::default(),
                host,
            }),
        }
    }

    pub(super) fn from_inner(inner: Rc<Inner>) -> Self {
        ToolRegistry { inner }
    }

    /// Initialize the registry with all tools.
    pub async fn initialize(
        &self,
        config: &Config,
        options: ToolRegistryOptions,
    ) -> Result<(), RegistryError> {
        if self.inner.initialized.get() {
            return Ok(());
        }

        let logger = get_logger().map_err(logger_error)?;
        let _ = logger.info("Initializing tool registry...", None);
        self.inner
            .read_only_mode
            .set(config.security.read_only_mode);

        self.register_builtin_tools(&options, config)?;

        // Strada.MCP tools as first-class Brain tools when available.
        if let Err((refused, detail)) = self.load_strada_mcp(config).await {
            *self.inner.load_failure.borrow_mut() = Some(StradaMcpLoadFailure {
                refused,
                detail: detail.clone(),
            });
            let _ = logger.error(
                if refused {
                    "Refused to load Strada.MCP from inside the Unity project"
                } else {
                    "Failed to load Strada.MCP tools"
                },
                Some(meta([("error", Value::String(detail.clone()))])),
            );
            if let Some(on_degraded) = &options.on_degraded {
                let mut notice = JsString::from(format!(
                    "Unity toolchain unavailable: Strada.MCP {}, so this session has none of its \
                     Unity tools — no scene building, no play-mode verification, no Asset Store \
                     lookup. Cause: ",
                    if refused { "was not loaded" } else { "failed to load" }
                ).as_str());
                notice.push(&detail);
                if !refused {
                    notice.push_str(
                        ". A vendored Strada.MCP needs its dependencies installed \
                         (`npm install` in Packages/Submodules/Strada.MCP) before any of them exist.",
                    );
                }
                on_degraded(&notice)?;
            }
        }

        // Plugin tools.
        if let Some(plugin_loader) = &self.inner.plugin_loader {
            match plugin_loader.load_all().await {
                Ok(plugin_tools) => {
                    // One by one: a tool that cannot be registered does not drop the ones
                    // after it.
                    let mut registered = 0;
                    for tool in plugin_tools {
                        let added =
                            classify_runtime_tool_metadata(tool.as_ref(), ToolCategory::Code)
                                .map_err(RegistryError::from)
                                .and_then(|metadata| self.register(tool.clone(), Some(metadata)));
                        match added {
                            Ok(()) => registered += 1,
                            Err(error) => {
                                let _ = logger.warn(
                                    "Skipped a plugin tool that could not be registered",
                                    Some(meta([
                                        ("tool", Value::from(tool.name().as_str())),
                                        ("error", Value::from(error.to_string().as_str())),
                                    ])),
                                );
                            }
                        }
                    }
                    let _ = logger.info(format!("Loaded {registered} plugin tools").as_str(), None);
                }
                Err(error) => {
                    let _ = logger.warn(
                        "Failed to load plugin tools",
                        Some(meta([("error", Value::from(error.to_string().as_str()))])),
                    );
                }
            }
        }

        self.inner.initialized.set(true);
        let _ = logger.info(
            format!("Tool registry initialized with {} tools", self.count()).as_str(),
            None,
        );
        let mut withheld = self.inner.withheld_for_read_only.borrow().clone();
        if !withheld.is_empty() {
            withheld.sort_by(|a, b| cmp16(a, b));
            let _ = logger.info(
                "READ_ONLY_MODE: tools not declared read-only were not registered",
                Some(meta([("withheld", strings(&withheld))])),
            );
        }
        #[cfg(any(test, feature = "test-hooks"))]
        test_edges::initialized(self);
        Ok(())
    }

    /// The `try` block around Strada.MCP; an `Err` is `(refused, detail)`.
    async fn load_strada_mcp(&self, config: &Config) -> Result<(), (bool, JsString)> {
        let logger = get_logger_safe();
        // `await import("./strada-mcp-tool-loader.js")`.
        yield_now().await;
        let load = (self.inner.host.strada_mcp)(config);
        let loaded =
            start(async move { load.await.map_err(|error| Rc::new(failure(&error))) }).await;
        let Some(runtime) = loaded.map_err(|failure| (*failure).clone())? else {
            return Ok(());
        };
        *self.inner.mcp_runtime.borrow_mut() = Some(runtime.clone());
        self.attach_strada_mcp(&runtime, logger)
    }

    fn attach_strada_mcp(
        &self,
        runtime: &Rc<StradaMcpRuntime>,
        logger: sb_log::SafeLogger,
    ) -> Result<(), (bool, JsString)> {
        let thrown = |message: JsString| (false, message);
        let result = register_strada_mcp_tools(self, runtime.tools(), Some(runtime))
            .map_err(|e| thrown(e.message))?;
        // Route batched operations through this registry.
        let resolver: Rc<dyn ToolResolver> = Rc::new(Resolver(Rc::downgrade(&self.inner)));
        for tool in runtime.tools() {
            if tool
                .set_tool_resolver(resolver.clone())
                .map_err(|e| thrown(e.message))?
            {
                let _ = logger.debug(
                    "Routed Strada.MCP batch operations through the Brain registry",
                    None,
                );
            }
        }
        runtime.bind_tool_metadata_map(self.inner.metadata.clone());
        let source = runtime.source();
        let status = runtime.get_status().map_err(|e| thrown(e.message))?;
        let _ = logger.info(
            "Loaded Strada.MCP tools into main toolchain",
            Some(meta([
                (
                    "sourcePath",
                    source.path.as_deref().map_or(Value::Undefined, Value::from),
                ),
                ("version", source.version.clone()),
                ("registered", (result.registered as f64).into()),
                ("skipped", (result.skipped as f64).into()),
                ("shadowedByBuiltin", strings(&result.shadowed)),
                ("resources", (status.resource_count as f64).into()),
                ("prompts", (status.prompt_count as f64).into()),
                ("bridgeState", Value::from(status.bridge_state.as_str())),
            ])),
        );
        Ok(())
    }

    /// Register a tool manually.
    pub fn register(
        &self,
        tool: Rc<dyn ITool>,
        metadata: Option<PartialToolMetadata>,
    ) -> Result<(), RegistryError> {
        let name = tool.name();
        if self.has(&name) {
            return Err(RegistryError::AlreadyRegistered(name));
        }

        // Judged on the metadata as passed, before the `readOnly ?? true` default below: a tool
        // that declares nothing is not a read-only tool.
        let traits = metadata.as_ref().map(|m| ReadOnlyToolTraits {
            read_only: m.read_only,
            read_only_inferred: m.read_only_inferred,
        });
        if !check_read_only_tool_access(&name, self.inner.read_only_mode.get(), traits).allowed {
            let mut withheld = self.inner.withheld_for_read_only.borrow_mut();
            if !withheld.contains(&name) {
                withheld.push(name.clone());
            }
            drop(withheld);
            let _ = get_logger_safe().debug(
                "Tool withheld in read-only mode",
                Some(meta([("tool", Value::from(name.as_str()))])),
            );
            return Ok(());
        }

        self.inner
            .withheld_for_read_only
            .borrow_mut()
            .retain(|withheld| *withheld != name);
        self.inner
            .tools
            .borrow_mut()
            .push((name.clone(), tool.clone()));
        self.changed(&name);

        if let Some(metadata) = metadata {
            let full = ToolMetadata {
                name: name.clone(),
                description: tool.description(),
                category: metadata.category.unwrap_or(ToolCategory::Code),
                dangerous: metadata.dangerous.unwrap_or(false),
                requires_confirmation: metadata.requires_confirmation.unwrap_or(false),
                read_only: metadata.read_only.unwrap_or(true),
                read_only_inferred: metadata.read_only_inferred,
                dependencies: metadata.dependencies,
                control_plane_only: Some(metadata.control_plane_only.unwrap_or(false)),
                requires_bridge: Some(metadata.requires_bridge.unwrap_or(false)),
                installed: Some(metadata.installed.unwrap_or(true)),
                available: Some(metadata.available.unwrap_or(true)),
                availability_reason: metadata.availability_reason,
            };
            let mut map = self.inner.metadata.borrow_mut();
            match map.iter_mut().find(|(key, _)| *key == name) {
                Some(slot) => slot.1 = full,
                None => map.push((name, full)),
            }
            drop(map);
            self.metadata_changed();
        }
        Ok(())
    }

    /// Register or update a tool: an old entry is removed first. Used by chain synthesis to
    /// update composite tools without throwing.
    pub fn register_or_update(
        &self,
        tool: Rc<dyn ITool>,
        metadata: Option<PartialToolMetadata>,
    ) -> Result<(), RegistryError> {
        let name = tool.name();
        if self.has(&name) {
            self.unregister(&name);
        }
        self.register(tool, metadata)
    }

    /// Puts `held` where the object `tool` is registered, under the same name: the original
    /// patches a method of the registered object, which this port does by wrapping it.
    pub fn replace_tool_object(&self, tool: &Rc<dyn ITool>, held: Rc<dyn ITool>) {
        let mut replaced = None;
        {
            let mut tools = self.inner.tools.borrow_mut();
            for (name, slot) in tools.iter_mut() {
                if std::ptr::addr_eq(Rc::as_ptr(slot), Rc::as_ptr(tool)) {
                    *slot = held.clone();
                    replaced = Some(name.clone());
                }
            }
        }
        if let Some(name) = replaced {
            self.changed(&name);
        }
    }

    /// `true` if the tool was found and removed.
    pub fn unregister(&self, name: &str) -> bool {
        if !self.has(name) {
            return false;
        }
        let removed: Vec<_> = {
            let mut tools = self.inner.tools.borrow_mut();
            let (removed, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut *tools)
                .into_iter()
                .partition(|(key, _)| key == name);
            *tools = kept;
            removed
        };
        self.inner
            .metadata
            .borrow_mut()
            .retain(|(key, _)| key != name);
        self.changed(name);
        drop(removed);
        true
    }

    /// Calls `listener` with the metadata map now and after every change of it, for a
    /// holder that reads the registry's map live.
    pub fn on_metadata(&self, listener: MetadataListener) {
        listener(&self.inner.metadata.borrow());
        self.inner.metadata_listeners.borrow_mut().push(listener);
    }

    fn metadata_changed(&self) {
        let listeners = self.inner.metadata_listeners.borrow().clone();
        for listener in listeners {
            listener(&self.inner.metadata.borrow());
        }
    }

    /// `get(name)` answers something else than before.
    fn changed(&self, name: &str) {
        let watchers: Vec<_> = {
            let mut watchers = self.inner.watchers.borrow_mut();
            watchers.retain(|watcher| watcher.strong_count() > 0);
            watchers.iter().filter_map(Weak::upgrade).collect()
        };
        for watcher in watchers {
            watcher.changed(name);
        }
    }

    /// Get a tool by name.
    pub fn get(&self, name: &str) -> Option<Rc<dyn ITool>> {
        self.inner
            .tools
            .borrow()
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, tool)| tool.clone())
    }

    /// Check if a tool exists.
    pub fn has(&self, name: &str) -> bool {
        self.inner.tools.borrow().iter().any(|(key, _)| key == name)
    }

    /// Tool count.
    pub fn count(&self) -> usize {
        self.inner.tools.borrow().len()
    }

    /// Execute a tool by name.
    pub async fn execute(
        &self,
        name: &str,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let tool = self.get(name);
        // Dispatch re-checks what registration decided, so a tool that reached the map another
        // way still cannot run in read-only mode.
        let withheld = self
            .inner
            .withheld_for_read_only
            .borrow()
            .iter()
            .any(|w| w == name);
        if tool.is_some() || withheld {
            let traits = self.get_metadata(name).map(|m| ReadOnlyToolTraits {
                read_only: Some(m.read_only),
                read_only_inferred: m.read_only_inferred,
            });
            let check = check_read_only_tool_access(name, self.inner.read_only_mode.get(), traits);
            if !check.allowed {
                return Ok(refusal(format!(
                    "{}\n\n{}",
                    check.error.as_deref().unwrap_or("undefined"),
                    check.suggestion.unwrap_or("undefined")
                )));
            }
        }
        let Some(tool) = tool else {
            // The caller's name verbatim and the first 10 registered ones, to diagnose typos.
            let mut available: Vec<String> = self
                .inner
                .tools
                .borrow()
                .iter()
                .map(|(key, _)| key.clone())
                .collect();
            available.sort_by(|a, b| cmp16(a, b));
            let total = available.len();
            let sample = available
                .iter()
                .take(10)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            let more = if total > 10 {
                format!(" (… +{} more)", total - 10)
            } else {
                String::new()
            };
            return Ok(refusal(format!(
                "Error: Tool '{name}' not found. Registry has {total} tool{}. \
                 Available (first 10 alphabetical): {}{more}",
                if total == 1 { "" } else { "s" },
                if sample.is_empty() { "<none>" } else { &sample },
            )));
        };
        tool.execute(input, context).await
    }

    /// Waits for the deferred registrations (heavy optional imports) to settle. Rejections are
    /// logged, not thrown.
    pub async fn wait_for_registrations(&self) -> Result<(), AppError> {
        let pending = self.inner.pending.borrow().clone();
        if pending.is_empty() {
            return Ok(());
        }
        let total = pending.len();
        for deferred in &pending {
            deferred.awaited.set(true);
        }
        let mut reasons: Vec<String> = Vec::new();
        // `await Promise.allSettled(…)`: a failure is a value here, so `all` waits for each.
        let results = all(pending.into_iter().map(|deferred| deferred.task).collect()).await;
        let rejected: Vec<AppError> = results.into_iter().filter_map(Result::err).collect();
        let logger = get_logger().map_err(logger_error)?;
        if !rejected.is_empty() {
            for error in &rejected {
                let _ = logger.warn(
                    "Deferred tool registration failed",
                    Some(meta([("reason", Value::from(error.message.as_str()))])),
                );
                reasons.push(error.message.clone());
            }
            let _ = logger.error(
                "One or more deferred tool registrations failed",
                Some(meta([
                    ("failures", (rejected.len() as f64).into()),
                    ("total", (total as f64).into()),
                    ("reasons", strings(&reasons)),
                ])),
            );
        }
        self.inner.pending.borrow_mut().clear();
        Ok(())
    }

    /// Queues a deferred registration. One that failed and that nothing waits for by the time
    /// the loop turns is an unhandled rejection, as the original's is.
    pub(super) fn defer(&self, registration: impl Future<Output = Result<(), AppError>> + 'static) {
        let deferred = Deferred {
            task: start(registration),
            awaited: Rc::default(),
        };
        let watched = deferred.clone();
        detach("tool registration", async move {
            let Err(error) = watched.task.await else {
                return Ok(());
            };
            set_immediate().await;
            if watched.awaited.get() {
                return Ok(());
            }
            Err(Thrown(error.message))
        });
        self.inner.pending.borrow_mut().push(deferred);
    }

    /// Clear all tools.
    pub fn clear(&self) -> Result<(), AppError> {
        self.shutdown()?;
        let removed = std::mem::take(&mut *self.inner.tools.borrow_mut());
        self.inner.metadata.borrow_mut().clear();
        self.metadata_changed();
        self.inner.withheld_for_read_only.borrow_mut().clear();
        self.inner.initialized.set(false);
        for (name, _) in &removed {
            self.changed(name);
        }
        Ok(())
    }

    pub fn shutdown(&self) -> Result<(), AppError> {
        let runtime = self.inner.mcp_runtime.borrow().clone();
        if let Some(runtime) = runtime {
            runtime
                .shutdown()
                .map_err(|e| AppError::new(e.message.to_string_lossy()))?;
        }
        *self.inner.mcp_runtime.borrow_mut() = None;
        Ok(())
    }

    /// READ_ONLY_MODE without `initialize`.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn set_read_only_mode(&self) {
        self.inner.read_only_mode.set(true);
    }

    /// Puts a stand-in where the loaded runtime is kept.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn set_strada_mcp_runtime(&self, runtime: Rc<dyn McpRuntimeHandle>) {
        *self.inner.mcp_runtime.borrow_mut() = Some(runtime);
    }
}

fn refusal(content: String) -> ToolExecutionResult {
    ToolExecutionResult {
        content: JsString::from(content.as_str()),
        is_error: Some(true),
        metadata: None,
    }
}

/// `(refused, detail)` of what the loader threw.
fn failure(error: &LoadError) -> (bool, JsString) {
    match error {
        LoadError::Untrusted(message) => (true, JsString::from(message.as_str())),
        LoadError::Thrown(thrown) => (false, thrown.message.clone()),
        LoadError::UntrustedPackage(_) => (false, JsString::from(error.to_string().as_str())),
    }
}

/// `{ get: (name) => this.get(name) }`.
struct Resolver(Weak<Inner>);

impl ToolResolver for Resolver {
    fn get(&self, name: &str) -> Option<Rc<dyn ITool>> {
        ToolRegistry::from_inner(self.0.upgrade()?).get(name)
    }

    fn names(&self) -> Vec<String> {
        let inner = self.0.upgrade();
        inner.map_or_else(Vec::new, |inner| {
            let tools = inner.tools.borrow();
            tools.iter().map(|(name, _)| name.clone()).collect()
        })
    }

    fn watch(&self, watcher: Weak<dyn ToolWatcher>) {
        if let Some(inner) = self.0.upgrade() {
            inner.watchers.borrow_mut().push(watcher);
        }
    }
}

impl ToolRegistryLike for ToolRegistry {
    fn has(&self, name: &str) -> bool {
        ToolRegistry::has(self, name)
    }

    fn register(&self, tool: Rc<dyn ITool>, metadata: RegisteredMetadata) {
        // The caller asked `has` first, which is all `register` throws for.
        let _ = ToolRegistry::register(
            self,
            tool,
            Some(PartialToolMetadata {
                category: Some(metadata.category),
                dangerous: metadata.dangerous,
                requires_confirmation: metadata.requires_confirmation,
                read_only: metadata.read_only,
                dependencies: Some(metadata.dependencies),
                requires_bridge: metadata.requires_bridge,
                available: metadata.available,
                availability_reason: metadata.availability_reason.map(|r| r.to_string_lossy()),
                ..empty_metadata()
            }),
        );
    }
}

#[async_trait::async_trait(?Send)]
impl ToolCatalog for ToolRegistry {
    fn register_or_update(
        &self,
        tool: Rc<dyn ITool>,
        metadata: Option<PartialToolMetadata>,
    ) -> Result<(), AppError> {
        ToolRegistry::register_or_update(self, tool, metadata).map_err(AppError::from)
    }

    fn unregister(&self, name: String) -> Result<bool, AppError> {
        Ok(ToolRegistry::unregister(self, &name))
    }

    fn get(&self, name: String) -> Result<Option<Rc<dyn ITool>>, AppError> {
        Ok(ToolRegistry::get(self, &name))
    }

    fn has(&self, name: String) -> Result<bool, AppError> {
        Ok(ToolRegistry::has(self, &name))
    }

    fn get_metadata(&self, name: String) -> Result<Option<ToolMetadata>, AppError> {
        Ok(ToolRegistry::get_metadata(self, &name))
    }

    async fn execute(
        &self,
        name: String,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        ToolRegistry::execute(self, &name, input, context).await
    }
}

/// What a test does to every registry once it is filled (`vi.spyOn` of `initialize` in the
/// original's tests). Never in a product build.
#[cfg(any(test, feature = "test-hooks"))]
pub mod test_edges {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::ToolRegistry;

    pub type Hook = Rc<dyn Fn(&ToolRegistry)>;

    thread_local! {
        static AFTER_INITIALIZE: RefCell<Option<Hook>> = RefCell::default();
    }

    /// `hook` is run at the end of each `initialize` from now on; `None` stops that.
    pub fn after_initialize(hook: Option<Hook>) {
        AFTER_INITIALIZE.set(hook);
    }

    pub(super) fn initialized(registry: &ToolRegistry) {
        if let Some(hook) = AFTER_INITIALIZE.with_borrow(Clone::clone) {
            hook(registry);
        }
    }
}
