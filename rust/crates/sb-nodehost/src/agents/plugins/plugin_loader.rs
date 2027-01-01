//! `agents/plugins/plugin-loader.ts`: tools loaded from plugin directories. The entry module is
//! imported in the Node helper, behind [`PluginHost`].

use std::cell::{Cell, RefCell};
use std::future::ready;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_interface::{ITool, namespace_runtime_tool};
use sb_js::json::{Object, Value};
use sb_js::path::{is_absolute, join, relative, resolve};
use sb_js::{DepthGuard, JsString, template_string};
use sb_log::node_fs::reason;
use sb_log::runtime_paths::safe_current_working_directory;
use sb_log::{Meta, MetaValue, get_logger_safe};
use sb_rt::{Task, start};

use crate::core::strada_mcp_tool_loader::{McpThrown, truthy};

const MAX_TOOL_NAME_LENGTH: usize = 64;

/// What a tool of the exported array answered when it was looked at.
#[derive(Clone, Debug, PartialEq)]
pub enum ExportedTool {
    /// Reading its members threw.
    Threw(McpThrown),
    /// `complete`: it has a name, a description, an input schema and an `execute` function.
    /// `name` is `String(tool.name)` where it is complete.
    Read { complete: bool, name: JsString },
}

/// An imported entry module.
pub trait PluginModule {
    /// The default export if it is an array, else the `tools` export if that is one.
    fn tools(&self) -> Option<Vec<ExportedTool>>;
    /// The tool at `index`, copied under `name` as `namespaceRuntimeTool` copies it.
    fn tool(&self, index: usize, name: &str) -> Result<Rc<dyn ITool>, McpThrown>;
}

/// `import()` of a plugin entry, a new module for every nonce.
pub trait PluginHost {
    fn import(&self, entry_path: &str, nonce: u64)
    -> Task<Result<Rc<dyn PluginModule>, McpThrown>>;
}

/// `plugin.json`.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginManifest {
    /// The whole parsed object.
    pub json: Object,
    pub name: String,
}

impl PluginManifest {
    fn shown_version(&self) -> String {
        match self.json.get("version") {
            None => "undefined".to_owned(),
            Some(version) => template_string(version, &mut DepthGuard::new(3_000))
                .unwrap_or_else(|_| "[object Object]".to_owned()),
        }
    }
}

#[derive(Clone)]
pub struct LoadedPlugin {
    pub manifest: PluginManifest,
    pub tools: Vec<Rc<dyn ITool>>,
    pub path: String,
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum PluginError {
    #[error("Plugin manifest missing required fields: name, entry")]
    MissingFields,
    #[error("Plugin name must be 1-32 characters of letters, digits, '_' or '-'")]
    BadName,
    #[error("Plugin entry path escapes plugin directory")]
    EntryEscapes,
    #[error("Plugin entry path resolves outside plugin directory")]
    EntryResolvesOutside,
    #[error("Plugin must export 'tools' array or default export an array of tools")]
    NoTools,
    #[error("Invalid tool in plugin '{0}': missing required ITool fields")]
    InvalidTool(String),
    #[error(
        "Invalid tool name in plugin '{plugin}': tool names must be letters, digits, '_' or '-', and '{registered}' must fit in 64 characters"
    )]
    InvalidToolName { plugin: String, registered: String },
    #[error("Plugin '{0}' not found")]
    NotFound(String),
    #[error("Failed to reload plugin '{0}'")]
    ReloadFailed(String),
    /// What a file call, `JSON.parse` or the module threw.
    #[error("{0}")]
    Thrown(String),
}

/// `^[A-Za-z0-9_-]+$`.
fn is_tool_word(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn cwd() -> String {
    safe_current_working_directory("/")
}

/// The message of a failed `fs/promises` call.
fn fs_error(error: &std::io::Error, call: &str, path: &str) -> PluginError {
    PluginError::Thrown(format!("{}, {call} '{path}'", reason(error)))
}

async fn realpath(path: &str) -> Result<String, PluginError> {
    ready(sb_log::node_fs::canonicalize(path))
        .await
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(|e| fs_error(&e, "realpath", path))
}

fn is_path_inside(base: &str, candidate: &str) -> bool {
    let step = relative(base, candidate, cwd);
    candidate == base || (!step.is_empty() && !step.starts_with("..") && !is_absolute(&step))
}

async fn resolve_entry(plugin_path: &str, entry: &str) -> Result<(String, String), PluginError> {
    let root = realpath(plugin_path).await?;
    let entry_path = resolve(&[&root, entry], cwd);
    let step = relative(&root, &entry_path, cwd);
    if step.starts_with("..") || is_absolute(&step) {
        return Err(PluginError::EntryEscapes);
    }
    let real = realpath(&entry_path).await?;
    if !is_path_inside(&root, &real) {
        return Err(PluginError::EntryResolvesOutside);
    }
    Ok((root, real))
}

fn member_of_null(manifest: &Value, key: &str) -> PluginError {
    let shown = match manifest {
        Value::Null => "null",
        _ => "undefined",
    };
    PluginError::Thrown(format!(
        "Cannot read properties of {shown} (reading '{key}')"
    ))
}

struct Inner {
    plugin_dirs: Vec<String>,
    host: Rc<dyn PluginHost>,
    /// In the order of the `Map`: a name set again keeps its place.
    loaded: RefCell<Vec<(String, Rc<LoadedPlugin>)>>,
    import_nonce: Cell<u64>,
}

impl Inner {
    fn set(&self, name: &str, plugin: Rc<LoadedPlugin>) {
        let mut loaded = self.loaded.borrow_mut();
        match loaded.iter_mut().find(|(n, _)| n == name) {
            Some(slot) => slot.1 = plugin,
            None => loaded.push((name.to_owned(), plugin)),
        }
    }
}

/// Loads tools from directories of the form `plugins/<name>/{plugin.json, <entry>}`.
#[derive(Clone)]
pub struct PluginLoader(Rc<Inner>);

impl PluginLoader {
    pub fn new(plugin_dirs: &[&str], host: Rc<dyn PluginHost>) -> Self {
        PluginLoader(Rc::new(Inner {
            plugin_dirs: plugin_dirs.iter().map(|d| resolve(&[d], cwd)).collect(),
            host,
            loaded: RefCell::default(),
            import_nonce: Cell::new(0),
        }))
    }

    /// Scans every directory and loads the valid plugins; all their tools.
    pub async fn load_all(&self) -> Result<Vec<Rc<dyn ITool>>, PluginError> {
        start(scan(self.0.clone(), Vec::new())).await
    }

    pub fn get_loaded_plugins(&self) -> Vec<Rc<LoadedPlugin>> {
        self.0
            .loaded
            .borrow()
            .iter()
            .map(|(_, p)| p.clone())
            .collect()
    }

    pub async fn reload_plugin(&self, name: &str) -> Result<Vec<Rc<dyn ITool>>, PluginError> {
        let existing = self
            .0
            .loaded
            .borrow()
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, p)| p.clone());
        let Some(existing) = existing else {
            return Err(PluginError::NotFound(name.to_owned()));
        };
        let reloaded = start(load_plugin(self.0.clone(), existing.path.clone())).await?;
        let Some(reloaded) = reloaded else {
            return Err(PluginError::ReloadFailed(name.to_owned()));
        };
        let tools = reloaded.tools.clone();
        self.0.set(name, reloaded);
        Ok(tools)
    }

    pub async fn reload_all(&self) -> Result<Vec<Rc<dyn ITool>>, PluginError> {
        let mut all: Vec<Rc<dyn ITool>> = Vec::new();
        let previous = std::mem::take(&mut *self.0.loaded.borrow_mut());
        for (name, existing) in &previous {
            match start(load_plugin(self.0.clone(), existing.path.clone())).await {
                Ok(Some(reloaded)) => {
                    all.extend(reloaded.tools.iter().cloned());
                    let version = reloaded.manifest.shown_version();
                    self.0.set(name, reloaded);
                    let _ = get_logger_safe()
                        .info(format!("Plugin reloaded: {name} v{version}").as_str(), None);
                }
                Ok(None) => {}
                Err(error) => {
                    let _ = get_logger_safe().error(
                        format!("Failed to reload plugin '{name}': {error}").as_str(),
                        None,
                    );
                    // Keep the old version on error.
                    self.0.set(name, existing.clone());
                    all.extend(existing.tools.iter().cloned());
                }
            }
        }
        // Also new plugins. The ones just reloaded are skipped.
        let skip = previous.iter().map(|(_, p)| p.path.clone()).collect();
        let new = start(scan(self.0.clone(), skip)).await?;
        let seen: Vec<String> = all.iter().map(|t| t.name()).collect();
        for tool in new {
            if !seen.contains(&tool.name()) {
                all.push(tool);
            }
        }
        Ok(all)
    }
}

/// The names of `readdir(dir, { withFileTypes: true })` that are directories, in libuv's order.
///. A link to a directory is not one.
fn subdirectories(dir: &str) -> Result<Vec<String>, PluginError> {
    let failed = |e: std::io::Error| fs_error(&e, "scandir", dir);
    let mut entries = std::fs::read_dir(sb_log::node_fs::named(dir))
        .map_err(failed)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(failed)?;
    sb_js::dir::libuv_order(&mut entries, std::fs::DirEntry::file_name);
    Ok(entries
        .into_iter()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect())
}

async fn scan(
    inner: Rc<Inner>,
    skip_roots: Vec<String>,
) -> Result<Vec<Rc<dyn ITool>>, PluginError> {
    let logger = get_logger_safe();
    let mut all: Vec<Rc<dyn ITool>> = Vec::new();
    for dir in &inner.plugin_dirs {
        match ready(std::fs::metadata(sb_log::node_fs::named(dir))).await {
            Ok(stat) if !stat.is_dir() => continue,
            Ok(_) => {}
            Err(_) => {
                let _ = logger.debug(format!("Plugin directory not found: {dir}").as_str(), None);
                continue;
            }
        }
        for entry in ready(subdirectories(dir)).await? {
            let plugin_path = join(&[dir, &entry]);
            let loaded: Result<(), PluginError> = async {
                if !skip_roots.is_empty() && skip_roots.contains(&realpath(&plugin_path).await?) {
                    return Ok(());
                }
                let plugin = start(load_plugin(inner.clone(), plugin_path.clone())).await?;
                if let Some(plugin) = plugin {
                    let name = plugin.manifest.name.clone();
                    inner.set(&name, plugin.clone());
                    all.extend(plugin.tools.iter().cloned());
                    let tools: Vec<Value> = plugin
                        .tools
                        .iter()
                        .map(|t| Value::from(t.name().as_str()))
                        .collect();
                    let meta: Meta = [("tools", MetaValue::Data(tools.into()))]
                        .into_iter()
                        .collect();
                    let _ = logger.info(
                        format!("Plugin loaded: {name} v{}", plugin.manifest.shown_version())
                            .as_str(),
                        Some(meta),
                    );
                }
                Ok(())
            }
            .await;
            if let Err(error) = loaded {
                let _ = logger.warn(
                    format!("Failed to load plugin at {plugin_path}: {error}").as_str(),
                    None,
                );
            }
        }
    }
    let _ = logger.info(
        format!(
            "Plugin loading complete: {} plugins, {} tools",
            inner.loaded.borrow().len(),
            all.len()
        )
        .as_str(),
        None,
    );
    Ok(all)
}

/// `null` where there is no manifest: not a plugin.
async fn load_plugin(
    inner: Rc<Inner>,
    plugin_path: String,
) -> Result<Option<Rc<LoadedPlugin>>, PluginError> {
    let manifest_path = join(&[&plugin_path, "plugin.json"]);
    let Ok(raw) = ready(std::fs::read(sb_log::node_fs::named(&manifest_path))).await else {
        return Ok(None);
    };
    let manifest = sb_js::json::parse(&String::from_utf8_lossy(&raw))
        .map_err(|e| PluginError::Thrown(e.message))?;
    let empty = Object::new();
    let json = match &manifest {
        Value::Null | Value::Undefined => return Err(member_of_null(&manifest, "name")),
        Value::Object(object) => object,
        _ => &empty,
    };
    let (name, entry) = (json.get("name"), json.get("entry"));
    if !name.is_some_and(truthy) || !entry.is_some_and(truthy) {
        return Err(PluginError::MissingFields);
    }
    // Checked before the entry is imported: a refused plugin runs no code.
    let Some(name) = name
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
        .filter(|n| is_tool_word(n) && sb_js::len16(n) <= 32)
    else {
        return Err(PluginError::BadName);
    };
    let entry = match entry {
        Some(Value::String(entry)) => entry.to_string_lossy(),
        other => {
            // `path.resolve` refuses anything but a string, after the root's `realpath`.
            realpath(&plugin_path).await?;
            return Err(PluginError::Thrown(format!(
                "The \"paths[1]\" argument must be of type string.{}",
                received(other)
            )));
        }
    };
    let root_path = plugin_path.clone();
    let (root, entry_path) = start(async move { resolve_entry(&root_path, &entry).await }).await?;

    inner.import_nonce.set(inner.import_nonce.get() + 1);
    let module = inner
        .host
        .import(&entry_path, inner.import_nonce.get())
        .await
        .map_err(|e| PluginError::Thrown(e.message.to_string_lossy()))?;

    let Some(exported) = module.tools() else {
        return Err(PluginError::NoTools);
    };
    let mut names = Vec::new();
    for tool in exported {
        match tool {
            ExportedTool::Threw(error) => {
                return Err(PluginError::Thrown(error.message.to_string_lossy()));
            }
            ExportedTool::Read {
                complete: false, ..
            } => {
                return Err(PluginError::InvalidTool(name));
            }
            ExportedTool::Read { name: tool, .. } => {
                let tool = tool.to_string_lossy();
                let registered = format!("plugin_{name}_{tool}");
                if !is_tool_word(&tool) || sb_js::len16(&registered) > MAX_TOOL_NAME_LENGTH {
                    return Err(PluginError::InvalidToolName {
                        plugin: name,
                        registered,
                    });
                }
                names.push(registered);
            }
        }
    }

    // Names are prefixed to avoid collisions, and the tools marked as plugin-loaded.
    let mut tools = Vec::new();
    for (index, registered) in names.iter().enumerate() {
        let tool = module
            .tool(index, registered)
            .map_err(|e| PluginError::Thrown(e.message.to_string_lossy()))?;
        tools.push(namespace_runtime_tool(tool, registered));
    }
    Ok(Some(Rc::new(LoadedPlugin {
        manifest: PluginManifest {
            json: json.clone(),
            name,
        },
        tools,
        path: root,
    })))
}

/// The end of Node's `ERR_INVALID_ARG_TYPE`.
fn received(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Undefined) => " Received undefined".to_owned(),
        Some(Value::Null) => " Received null".to_owned(),
        Some(Value::Bool(b)) => format!(" Received type boolean ({b})"),
        Some(Value::Number(n)) => format!(
            " Received type number ({})",
            sb_js::number::number_to_string(*n)
        ),
        Some(Value::Array(_)) => " Received an instance of Array".to_owned(),
        Some(_) => " Received an instance of Object".to_owned(),
    }
}

/// An `AppError` for a tool of a plugin that rejected.
pub(crate) fn rejected(error: &McpThrown) -> AppError {
    AppError::new(error.message.to_string_lossy())
}
