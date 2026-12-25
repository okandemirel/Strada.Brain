//! `plugins/registry.ts`: registration, dependency-ordered initialization and disposal.
//!
//! A plugin whose dependency chain is missing, cyclic or failed is recorded as failed with the
//! reason and never touched; the others are initialized in dependency order and disposed in the
//! reverse order.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use hashlink::{LinkedHashMap, LinkedHashSet};
use sb_js::json::{Value, stringify};
use sb_js::{DepthGuard, inspect_str, template_string};
use sb_log::{Meta, logger};
use sb_rt::{Task, start, yield_now};

use crate::error::SkillError;

/// What `PluginMetadata` carries that the registry reads.
#[derive(Clone, Debug, Default)]
pub struct PluginMetadata {
    pub name: String,
    pub version: String,
    pub description: String,
    pub capabilities: Vec<Value>,
    /// The declared dependency list, whatever was declared.
    pub dependencies: Option<Value>,
}

pub trait Plugin {
    fn metadata(&self) -> &PluginMetadata;
    /// `initialize()`, called after every dependency is initialized.
    fn initialize(&self) -> Task<Result<(), SkillError>>;
    fn dispose(&self) -> Task<Result<(), SkillError>>;
    /// The adapter's `getToolNames?()`.
    fn tool_names(&self) -> Vec<String> {
        Vec::new()
    }
}

#[derive(Default)]
pub struct PluginRegistry {
    plugins: RefCell<LinkedHashMap<String, Rc<dyn Plugin>>>,
    initialized: RefCell<HashSet<String>>,
    init_failures: RefCell<LinkedHashMap<String, String>>,
    initializing: RefCell<Option<Task<Result<(), SkillError>>>>,
}

/// An initialization order and, for the rest, why each can never be initialized.
pub struct Partition<T> {
    pub order: Vec<T>,
    /// Node to reason, in the order the reasons were found.
    pub unresolvable: LinkedHashMap<String, String>,
}

/// What the registry says, to the logger or, without one, to the console as `console` does.
fn say(level: &str, message: &str, fields: &[(&str, Value)]) {
    if let Some(logger) = logger() {
        let mut meta = Meta::new();
        for (key, value) in fields {
            meta.insert(*key, value.clone());
        }
        // A log call never fails its caller.
        let _ = match level {
            "info" => logger.info(message, Some(meta)),
            "warn" => logger.warn(message, Some(meta)),
            _ => logger.error(message, Some(meta)),
        };
        return;
    }
    let line = format!("{message} {}", inspect_object(fields));
    if level == "info" {
        println!("{line}");
    } else {
        eprintln!("{line}");
    }
}

/// `util.inspect` of an object of strings and string arrays, up to six entries an array.
fn inspect_object(fields: &[(&str, Value)]) -> String {
    let shown = |value: &Value| match value {
        Value::String(s) => inspect_str(&s.to_string_lossy()),
        Value::Array(items) if items.is_empty() => "[]".to_owned(),
        Value::Array(items) => {
            let inner: Vec<String> = items
                .iter()
                .map(|i| match i {
                    Value::String(s) => inspect_str(&s.to_string_lossy()),
                    other => stringify(other).unwrap_or_default(),
                })
                .collect();
            format!("[ {} ]", inner.join(", "))
        }
        other => stringify(other).unwrap_or_default(),
    };
    let entries: Vec<String> = fields
        .iter()
        .map(|(key, value)| format!("{key}: {}", shown(value)))
        .collect();
    let width: usize = entries.iter().map(|e| sb_js::len16(e) + 2).sum();
    if width + 2 <= 72 {
        format!("{{ {} }}", entries.join(", "))
    } else {
        format!("{{\n  {}\n}}", entries.join(",\n  "))
    }
}

impl PluginRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Throws when a plugin of the same name is registered.
    pub fn register(&self, plugin: Rc<dyn Plugin>) -> Result<(), SkillError> {
        let meta = plugin.metadata();
        let name = meta.name.clone();
        if self.plugins.borrow().contains_key(&name) {
            return Err(SkillError::Refused(format!(
                "Plugin '{name}' is already registered"
            )));
        }
        let fields = [
            ("name", Value::from(name.as_str())),
            ("version", Value::from(meta.version.as_str())),
            ("capabilities", Value::Array(meta.capabilities.clone())),
        ];
        self.plugins.borrow_mut().insert(name, plugin);
        say("info", "[PluginRegistry] Registered plugin", &fields);
        Ok(())
    }

    pub fn get_all(&self) -> Vec<Rc<dyn Plugin>> {
        self.plugins.borrow().values().cloned().collect()
    }

    pub fn is_initialized(&self, name: &str) -> bool {
        self.initialized.borrow().contains(name)
    }

    /// Why a plugin was not initialized by the last `initialize_all()`.
    pub fn initialization_error(&self, name: &str) -> Option<String> {
        self.init_failures.borrow().get(name).cloned()
    }

    /// Initializes every registered plugin in dependency order; concurrent calls share one run.
    pub async fn initialize_all(self: Rc<Self>) -> Result<(), SkillError> {
        let running = self.initializing.borrow().clone();
        if let Some(running) = running {
            // A promise returned from an async function settles the caller two ticks later.
            let outcome = running.await;
            yield_now().await;
            yield_now().await;
            return outcome;
        }
        let run = start(self.clone().do_initialize_all());
        *self.initializing.borrow_mut() = Some(run.clone());
        let outcome = run.await;
        *self.initializing.borrow_mut() = None;
        outcome
    }

    async fn do_initialize_all(self: Rc<Self>) -> Result<(), SkillError> {
        let Partition {
            order,
            unresolvable,
        } = self.partition_by_dependencies()?;
        for (name, reason) in unresolvable {
            if self.is_initialized(&name) {
                continue;
            }
            self.fail(&name, &reason);
            say(
                "warn",
                "[PluginRegistry] Plugin excluded from initialization",
                &[
                    ("name", name.as_str().into()),
                    ("reason", reason.as_str().into()),
                ],
            );
        }
        for plugin in order {
            let name = plugin.metadata().name.clone();
            if self.is_initialized(&name) {
                continue;
            }
            let failed = dependency_names(plugin.metadata().dependencies.as_ref())
                .into_iter()
                .find(|dep| !self.is_initialized(dep));
            if let Some(dep) = failed {
                let why = self
                    .initialization_error(&dep)
                    .unwrap_or_else(|| "unknown".to_owned());
                let reason = format!("Dependency '{dep}' failed to initialize: {why}");
                self.fail(&name, &reason);
                say(
                    "warn",
                    "[PluginRegistry] Plugin skipped: dependency not initialized",
                    &[
                        ("name", name.as_str().into()),
                        ("reason", reason.as_str().into()),
                    ],
                );
                continue;
            }
            match plugin.initialize().await {
                Ok(()) => {
                    self.initialized.borrow_mut().insert(name.clone());
                    self.init_failures.borrow_mut().remove(&name);
                    say(
                        "info",
                        "[PluginRegistry] Initialized plugin",
                        &[("name", name.as_str().into())],
                    );
                }
                Err(error) => {
                    let message = error.to_string();
                    self.fail(&name, &message);
                    say(
                        "warn",
                        "[PluginRegistry] Failed to initialize plugin",
                        &[
                            ("name", name.as_str().into()),
                            ("error", message.as_str().into()),
                        ],
                    );
                }
            }
        }
        Ok(())
    }

    fn fail(&self, name: &str, reason: &str) {
        self.init_failures
            .borrow_mut()
            .replace(name.to_owned(), reason.to_owned());
    }

    /// Disposes every initialized plugin in reverse dependency order.
    pub async fn dispose_all(self: Rc<Self>) -> Result<(), SkillError> {
        let mut sorted = self.partition_by_dependencies()?.order;
        sorted.reverse();
        for plugin in sorted {
            let name = plugin.metadata().name.clone();
            if !self.is_initialized(&name) {
                continue;
            }
            match plugin.dispose().await {
                Ok(()) => say(
                    "info",
                    "[PluginRegistry] Disposed plugin",
                    &[("name", name.as_str().into())],
                ),
                Err(error) => {
                    // `String(error)`.
                    let shown = format!("{}: {error}", error.name());
                    say(
                        "error",
                        "[PluginRegistry] Error disposing plugin",
                        &[
                            ("name", name.as_str().into()),
                            ("error", shown.as_str().into()),
                        ],
                    );
                }
            }
            self.initialized.borrow_mut().remove(&name);
        }
        Ok(())
    }

    /// The registered plugins split into an initialization order and the unresolvable ones.
    pub fn partition_by_dependencies(&self) -> Result<Partition<Rc<dyn Plugin>>, SkillError> {
        let plugins = self.plugins.borrow().clone();
        let graph: Vec<(String, Option<Value>)> = plugins
            .iter()
            .map(|(name, plugin)| (name.clone(), plugin.metadata().dependencies.clone()))
            .collect();
        let partition = partition_dependency_graph(&graph)?;
        Ok(Partition {
            order: partition
                .order
                .iter()
                .filter_map(|name| plugins.get(name).cloned())
                .collect(),
            unresolvable: partition.unresolvable,
        })
    }
}

/// The names of a list that passed [`dependency_list_problem`].
fn dependency_names(raw: Option<&Value>) -> Vec<String> {
    raw.and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(|v| v.as_str().map(sb_js::JsString::to_string_lossy))
        .collect()
}

/// Splits a dependency graph (node to declared dependency list) into a dependencies-first order
/// over the nodes whose whole chain is present and acyclic, and the rest with a reason each.
/// The verdict of a node does not depend on the order of the input.
pub fn partition_dependency_graph(
    input: &[(String, Option<Value>)],
) -> Result<Partition<String>, SkillError> {
    let mut unresolvable = LinkedHashMap::new();
    let mut graph: LinkedHashMap<String, Vec<String>> = LinkedHashMap::new();
    for (name, raw) in input {
        let deps = match dependency_list_problem(raw.as_ref())? {
            Some(problem) => {
                unresolvable.replace(name.clone(), problem);
                Vec::new()
            }
            None => dependency_names(raw.as_ref()),
        };
        graph.replace(name.clone(), deps);
    }
    let malformed: HashSet<String> = unresolvable.keys().cloned().collect();

    // Fixpoint: a node is resolvable once every dependency is.
    let mut resolvable = HashSet::new();
    let mut grew = true;
    while grew {
        grew = false;
        for (name, deps) in &graph {
            if resolvable.contains(name) || malformed.contains(name) {
                continue;
            }
            if deps.iter().all(|d| resolvable.contains(d)) {
                resolvable.insert(name.clone());
                grew = true;
            }
        }
    }

    let reaches = |from: &str, target: &str| {
        let mut seen = HashSet::new();
        let mut stack = vec![from];
        while let Some(current) = stack.pop() {
            if current == target {
                return true;
            }
            if seen.insert(current) {
                stack.extend(graph.get(current).into_iter().flatten().map(String::as_str));
            }
        }
        false
    };

    for (name, deps) in &graph {
        if resolvable.contains(name) || malformed.contains(name) {
            continue;
        }
        let reason = if let Some(missing) = deps.iter().find(|d| !graph.contains_key(*d)) {
            format!("depends on '{missing}' which is not registered")
        } else if let Some(cyclic) = deps.iter().find(|d| reaches(d, name)) {
            format!("circular dependency: '{name}' -> '{cyclic}' -> ... -> '{name}'")
        } else {
            let blocked = deps
                .iter()
                .find(|d| !resolvable.contains(*d))
                .map(String::as_str)
                .unwrap_or_default();
            if malformed.contains(blocked) {
                format!("depends on '{blocked}' whose dependency list is malformed")
            } else {
                format!("depends on '{blocked}' which cannot be initialized")
            }
        };
        unresolvable.replace(name.clone(), reason);
    }

    // Dependencies first over the resolvable subgraph, which is acyclic.
    let mut order = LinkedHashSet::new();
    let mut visited = HashSet::new();
    for name in graph.keys().filter(|n| resolvable.contains(*n)) {
        let mut stack = vec![(name.as_str(), false)];
        while let Some((node, done)) = stack.pop() {
            if done {
                order.insert(node.to_owned());
                continue;
            }
            if !visited.insert(node) {
                continue;
            }
            stack.push((node, true));
            let deps = graph.get(node).into_iter().flatten();
            stack.extend(deps.rev().map(|d| (d.as_str(), false)));
        }
    }
    Ok(Partition {
        order: order.into_iter().collect(),
        unresolvable,
    })
}

/// Why a declared dependency list cannot be used, or `None` for a list of names or nothing.
pub fn dependency_list_problem(raw: Option<&Value>) -> Result<Option<String>, SkillError> {
    let items = match raw {
        None | Some(Value::Undefined | Value::Null) => return Ok(None),
        Some(Value::Array(items)) => items,
        Some(other) => {
            return Ok(Some(format!(
                "dependency list must be an array of skill names, got {}",
                describe_scalar(other)?
            )));
        }
    };
    let bad = items
        .iter()
        .position(|d| !matches!(d, Value::String(s) if !s.is_empty()));
    let Some(bad) = bad else {
        return Ok(None);
    };
    let entry = items
        .get(bad)
        .map_or_else(|| Ok(String::new()), describe_scalar)?;
    Ok(Some(format!(
        "dependency list must contain only skill names, entry #{bad} is {entry}"
    )))
}

fn describe_scalar(value: &Value) -> Result<String, SkillError> {
    let kind = match value {
        Value::String(s) => return Ok(format!("the string \"{}\"", s.to_string_lossy())),
        Value::Null => return Ok("null".to_owned()),
        Value::Array(_) => return Ok("an array".to_owned()),
        Value::Undefined => return Ok("undefined undefined".to_owned()),
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::Object(_) => "object",
    };
    let shown = stringify(value).or_else(|_| template_string(value, &mut DepthGuard::new(2000)))?;
    Ok(format!("{kind} {shown}"))
}
