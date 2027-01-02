//! `skills/skill-manager.ts`: the lifecycle of skills around the plugin registry. Discovery,
//! gating, env injection, trust, tool loading and registration, in that order.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::skills::types::{SkillConfig, SkillEntry, SkillManifest, SkillStatus, SkillTier};
use sb_js::json::{Object, Value};
use sb_js::{DepthGuard, JsString, path, template_string};
use sb_log::{Meta, get_logger_safe};
use sb_rt::{Task, set_immediate, start};

use super::frontmatter_parser::parse_frontmatter;
use super::manager::admission::{disabled_by_user, env_overrides};
use super::manager::deps::DependencyFailureExplainer;
use super::manager::lifecycle::create_skill_plugin;
use super::manager::shadowing::{project_of, resolve_shadowed_skills, withheld_inject_reason};
use super::manifest::{
    manifest_from, raw_requires, raw_skill_dependencies, without_inject_always, without_skills_gate,
};
use super::skill_config::read_skill_config;
use super::skill_env_injector::SkillEnvInjector;
use super::skill_gating::{GateResult, GateWorld, check_gates, truthy};
use super::skill_loader::{
    DiscoverOptions, DiscoveredSkill, LoaderWorld, discover_skills, load_skill_tools,
};
use super::skill_trust::{SkillTrustVerdict, assess_workspace_skill_trust};
use super::{World, read_text};
use crate::error::SkillError;
use crate::plugins::registry::{
    PluginRegistry, dependency_list_problem, partition_dependency_graph,
};

pub use super::manager::lifecycle::{ToolRegistrar, ToolRemover};

/// The modules the manager calls, each started as the original calls it.
pub trait SkillCollaborators {
    fn read_config(&self) -> Task<SkillConfig>;
    /// `discoverSkills(projectRoot, extraDirs, { includeShadowed: true })`.
    fn discover(
        &self,
        project_root: Option<String>,
        extra_dirs: Option<Vec<String>>,
    ) -> Task<Vec<DiscoveredSkill>>;
    fn check_gates(
        &self,
        requires: Option<Value>,
        app_config: Option<Object>,
    ) -> Task<Result<GateResult, SkillError>>;
    fn load_tools(&self, skill: DiscoveredSkill) -> Task<Result<Vec<Rc<dyn ITool>>, SkillError>>;
}

/// The real modules.
struct Modules(LoaderWorld);

impl SkillCollaborators for Modules {
    fn read_config(&self) -> Task<SkillConfig> {
        start(read_skill_config(self.0.world.clone()))
    }

    fn discover(
        &self,
        project_root: Option<String>,
        extra_dirs: Option<Vec<String>>,
    ) -> Task<Vec<DiscoveredSkill>> {
        start(discover_skills(
            self.0.clone(),
            project_root,
            extra_dirs,
            DiscoverOptions {
                include_shadowed: true,
            },
        ))
    }

    fn check_gates(
        &self,
        requires: Option<Value>,
        app_config: Option<Object>,
    ) -> Task<Result<GateResult, SkillError>> {
        let world = GateWorld {
            env: self.0.world.env.clone(),
            host: self.0.world.host.clone(),
        };
        start(
            async move { check_gates(&world, requires.as_ref(), app_config.as_ref(), None).await },
        )
    }

    fn load_tools(&self, skill: DiscoveredSkill) -> Task<Result<Vec<Rc<dyn ITool>>, SkillError>> {
        start(load_skill_tools(self.0.clone(), skill))
    }
}

/// What `loadSingle` hands back: the entry and, for an active load, the tools the registrar took.
#[derive(Clone)]
pub struct HotLoaded {
    pub entry: SkillEntry,
    pub tools: Option<Vec<Rc<dyn ITool>>>,
}

struct State {
    injector: SkillEnvInjector,
    entries: LinkedHashMap<String, SkillEntry>,
    entries_cache: Option<Rc<Vec<SkillEntry>>>,
    registrar: Option<ToolRegistrar>,
    remover: Option<ToolRemover>,
    app_config: Option<Object>,
}

struct Inner {
    world: World,
    modules: Rc<dyn SkillCollaborators>,
    registry: Rc<PluginRegistry>,
    state: RefCell<State>,
}

/// A skill that passed its own checks.
#[derive(Clone)]
struct Candidate {
    skill: DiscoveredSkill,
    unevaluated: Option<String>,
    inject_withheld: Option<String>,
}

#[derive(Clone)]
pub struct SkillManager(Rc<Inner>);

/// The key a hot-loaded name has in the maps of the manager: a text is its own key, a number or
/// boolean is apart from the text it reads as, and an array or object is never the same twice.
fn name_key(name: &Value, as_text: &str) -> String {
    thread_local! {
        static OBJECTS: Cell<u64> = const { Cell::new(0) };
    }
    match name {
        Value::String(_) => as_text.to_owned(),
        Value::Array(_) | Value::Object(_) => OBJECTS.with(|n| {
            n.set(n.get() + 1);
            format!("\0object {}", n.get())
        }),
        _ => format!("\0{as_text}"),
    }
}

fn text(value: &str) -> Option<JsString> {
    (!value.is_empty()).then(|| value.into())
}

impl SkillManager {
    pub fn new(loader: LoaderWorld) -> Self {
        let world = loader.world.clone();
        Self::with_collaborators(world, Rc::new(Modules(loader)))
    }

    pub fn with_collaborators(world: World, modules: Rc<dyn SkillCollaborators>) -> Self {
        let state = State {
            injector: SkillEnvInjector::new(world.env.clone()),
            entries: LinkedHashMap::new(),
            entries_cache: None,
            registrar: None,
            remover: None,
            app_config: None,
        };
        SkillManager(Rc::new(Inner {
            world,
            modules,
            registry: Rc::new(PluginRegistry::new()),
            state: RefCell::new(state),
        }))
    }

    /// The app-level Config that `requires.config` dot paths are resolved against.
    pub fn set_app_config(&self, config: Option<Object>) {
        self.0.state.borrow_mut().app_config = config;
    }

    /// Wires the manager to the application's tool registry, before `load_all`.
    pub fn set_tool_registrar(&self, registrar: ToolRegistrar, remover: ToolRemover) {
        let mut state = self.0.state.borrow_mut();
        state.registrar = Some(registrar);
        state.remover = Some(remover);
    }

    /// Records a skill that will not be registered, and takes its env off.
    fn park(&self, skill: &DiscoveredSkill, status: SkillStatus, reason: Option<&str>) {
        self.park_as(&skill.manifest.name, skill, status, reason);
    }

    fn park_as(
        &self,
        key: &str,
        skill: &DiscoveredSkill,
        status: SkillStatus,
        reason: Option<&str>,
    ) {
        let mut state = self.0.state.borrow_mut();
        state.injector.restore(key);
        let mut entry = skill.entry(status);
        entry.gate_reason = reason.and_then(text);
        state.entries.replace(key.to_owned(), entry);
    }

    fn park_failed(&self, skill: &DiscoveredSkill, error: &SkillError) {
        let message = error.to_string();
        let name = &skill.manifest.name;
        self.park(
            skill,
            SkillStatus::Error,
            Some(&format!("Unexpected error: {message}")),
        );
        warn_with_error(&format!("Skill \"{name}\" registration failed"), &message);
    }

    /// Discovers, gates, loads and registers all skills. A skill is "active" only once its
    /// initialize succeeded; the env of every other one is restored.
    pub fn load_all(
        &self,
        project_root: Option<String>,
        extra_dirs: Option<Vec<String>>,
    ) -> Task<Result<Vec<SkillEntry>, SkillError>> {
        start(self.clone().do_load_all(project_root, extra_dirs))
    }

    async fn do_load_all(
        self,
        project_root: Option<String>,
        extra_dirs: Option<Vec<String>>,
    ) -> Result<Vec<SkillEntry>, SkillError> {
        let logger = get_logger_safe();
        let inner = self.0.clone();
        let config = inner.modules.read_config().await;
        // An unreadable skills.json may hold `enabled: false` entries: managed skills (third
        // party code) stay off until it is repaired.
        let unreadable = config
            .unreadable
            .as_ref()
            .filter(|why| !why.is_empty())
            .map(|why| {
                format!(
                    "~/.strada/skills.json could not be read ({}), so managed skills stay \
                     disabled until it is repaired",
                    why.to_string_lossy()
                )
            });
        if let Some(message) = &unreadable {
            let _ = logger.error(format!("SkillManager: {message}").as_str(), None);
        }
        // Which copy of a name wins is decided after the workspace trust verdict.
        let trust = Rc::new(RefCell::new(HashMap::new()));
        let found = inner
            .modules
            .discover(project_root.clone(), extra_dirs)
            .await;
        let discovered = start(resolve_shadowed_skills(
            inner.world.clone(),
            found,
            project_root.clone(),
            trust.clone(),
        ))
        .await;

        let mut candidates: LinkedHashMap<String, Candidate> = LinkedHashMap::new();
        for skill in discovered {
            if let Err(error) = self
                .admit(
                    &skill,
                    &config,
                    unreadable.as_deref(),
                    project_root.as_deref(),
                    &trust,
                    &mut candidates,
                )
                .await
            {
                self.park_failed(&skill, &error);
            }
        }

        // The whole `requires.skills` graph of the survivors, before anything registers.
        let graph_input: Vec<(String, Option<Value>)> = candidates
            .iter()
            .map(|(name, c)| {
                let skills = raw_skill_dependencies(&c.skill.manifest)
                    .filter(|v| !matches!(v, Value::Null | Value::Undefined));
                (
                    name.clone(),
                    Some(skills.unwrap_or(Value::Array(Vec::new()))),
                )
            })
            .collect();
        let partition = partition_dependency_graph(&graph_input)?;
        let graph: LinkedHashMap<String, Vec<String>> = graph_input
            .iter()
            .map(|(name, deps)| {
                let deps = deps
                    .as_ref()
                    .and_then(Value::as_array)
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|d| d.as_str().map(JsString::to_string_lossy))
                    .collect();
                (name.clone(), deps)
            })
            .collect();
        let explained: Vec<(String, String)> = {
            // One explainer: what it said of a skill while explaining another stands. It looks up
            // entries only of names outside the graph, so parking these first changes nothing.
            let entries = &inner.state.borrow().entries;
            let mut explainer =
                DependencyFailureExplainer::new(&partition.unresolvable, &graph, entries);
            let mut reasons = Vec::new();
            for name in partition.unresolvable.keys() {
                reasons.push((name.clone(), explainer.explain(name)?));
            }
            reasons
        };
        for (name, reason) in explained {
            if let Some(candidate) = candidates.get(&name) {
                self.park(&candidate.skill, SkillStatus::Gated, Some(&reason));
                let _ = logger.info(format!("Skill \"{name}\" gated: {reason}").as_str(), None);
            }
        }

        let mut registered: Vec<(String, Candidate)> = Vec::new();
        for name in &partition.order {
            let Some(candidate) = candidates.get(name).cloned() else {
                continue;
            };
            let skill = &candidate.skill;
            let tools = match inner.modules.load_tools(skill.clone()).await {
                Ok(tools) => tools,
                Err(error) => {
                    let message = error.to_string();
                    self.park(
                        skill,
                        SkillStatus::Error,
                        Some(&format!("Tool loading failed: {message}")),
                    );
                    warn_with_error(&format!("Skill \"{name}\" tool loading failed"), &message);
                    continue;
                }
            };
            let registrar = inner.state.borrow().registrar.clone();
            match inner
                .registry
                .register(create_skill_plugin(skill, tools, registrar))
            {
                Ok(()) => registered.push((name.clone(), candidate)),
                Err(error) => self.park_failed(skill, &error),
            }
        }

        // Never aborts the batch.
        if let Err(error) = start(inner.registry.clone().initialize_all()).await {
            warn_with_error(
                "SkillManager: some skills failed during initialization",
                &error.to_string(),
            );
        }

        for (name, candidate) in registered {
            let Candidate {
                skill,
                unevaluated,
                inject_withheld,
            } = candidate;
            if !inner.registry.is_initialized(&name) {
                let why = inner
                    .registry
                    .initialization_error(&name)
                    .unwrap_or_else(|| "unknown".to_owned());
                let reason = format!("Initialization failed: {why}");
                self.park(&skill, SkillStatus::Error, Some(&reason));
                let _ = logger.warn(format!("Skill \"{name}\" {reason}").as_str(), None);
                continue;
            }
            // A gate that was not measured stays visible on the active entry.
            if let Some(unevaluated) = &unevaluated {
                let _ = logger.info(
                    format!("Skill \"{name}\" activated with an unevaluated gate: {unevaluated}")
                        .as_str(),
                    None,
                );
            }
            let mut entry = skill.entry(SkillStatus::Active);
            entry.gate_reason = unevaluated.as_deref().and_then(text);
            entry.inject_withheld = inject_withheld.as_deref().and_then(text);
            entry.body = skill.body.clone().filter(|b| !b.is_empty());
            inner.state.borrow_mut().entries.replace(name, entry);
        }

        let mut state = inner.state.borrow_mut();
        let count = |status: SkillStatus| {
            Value::Number(
                state
                    .entries
                    .values()
                    .filter(|e| e.status == status)
                    .count() as f64,
            )
        };
        let mut meta = Meta::new();
        meta.insert("active", count(SkillStatus::Active));
        meta.insert("disabled", count(SkillStatus::Disabled));
        meta.insert("gated", count(SkillStatus::Gated));
        meta.insert("untrusted", count(SkillStatus::Untrusted));
        meta.insert("error", count(SkillStatus::Error));
        let _ = logger.info(
            format!("SkillManager loaded {} skill(s)", state.entries.len()).as_str(),
            Some(meta),
        );
        state.entries_cache = None;
        Ok(state.entries.values().cloned().collect())
    }

    /// The per-skill checks of `load_all`.
    async fn admit(
        &self,
        skill: &DiscoveredSkill,
        config: &SkillConfig,
        unreadable: Option<&str>,
        project_root: Option<&str>,
        trust: &Rc<RefCell<HashMap<String, SkillTrustVerdict>>>,
        candidates: &mut LinkedHashMap<String, Candidate>,
    ) -> Result<(), SkillError> {
        let logger = get_logger_safe();
        let inner = &self.0;
        let name = skill.manifest.name.clone();
        if disabled_by_user(config, &name) {
            self.park(skill, SkillStatus::Disabled, None);
            let _ = logger.debug(
                format!("Skill \"{name}\" is disabled by user config").as_str(),
                None,
            );
            return Ok(());
        }
        if let Some(why) = unreadable.filter(|_| skill.tier == SkillTier::Managed) {
            self.park(skill, SkillStatus::Disabled, Some(why));
            return Ok(());
        }

        // A `requires.skills` that is not a list parks this skill alone.
        let dependencies = raw_skill_dependencies(&skill.manifest);
        if let Some(problem) = dependency_list_problem(dependencies.as_ref())? {
            let reason = format!("requires.skills must be an array of skill names ({problem})");
            self.park(skill, SkillStatus::Gated, Some(&reason));
            let _ = logger.warn(format!("Skill \"{name}\" gated: {reason}").as_str(), None);
            return Ok(());
        }

        // The overlay goes on before the gate, which may read a variable it sets.
        if let Some(env) = env_overrides(config, &name) {
            inner.state.borrow_mut().injector.inject(&name, &env)?;
        }

        // `requires.skills` is measured by the graph preflight, not by the gate.
        let app_config = inner.state.borrow().app_config.clone();
        let gate = inner
            .modules
            .check_gates(
                without_skills_gate(raw_requires(&skill.manifest)),
                app_config,
            )
            .await?;
        if !gate.passed {
            self.park(skill, SkillStatus::Gated, Some(&gate.reasons.join("; ")));
            let _ = logger.info(
                format!("Skill \"{name}\" gated: {}", gate.reasons.join(", ")).as_str(),
                None,
            );
            return Ok(());
        }

        // A workspace skill runs code of the checkout: without an approval outside the project
        // it is not imported.
        let mut inject_withheld = None;
        if skill.tier == SkillTier::Workspace {
            let root = project_root.map_or_else(|| project_of(&skill.path), str::to_owned);
            let known = trust.borrow().get(&skill.path).cloned();
            let verdict = match known {
                Some(verdict) => verdict,
                None => {
                    start(assess_workspace_skill_trust(
                        inner.world.clone(),
                        root.clone(),
                        skill.path.clone(),
                        name.clone(),
                        None,
                    ))
                    .await?
                }
            };
            if !verdict.trusted {
                let reason = verdict.reason.unwrap_or_default();
                self.park(skill, SkillStatus::Untrusted, Some(&reason));
                let _ = logger.warn(
                    format!("Skill \"{name}\" untrusted: {reason}").as_str(),
                    None,
                );
                return Ok(());
            }
            inject_withheld = start(withheld_inject_reason(
                inner.world.clone(),
                skill.clone(),
                root,
                verdict,
            ))
            .await;
        }

        let unevaluated = gate
            .unevaluated
            .filter(|u| !u.is_empty())
            .map(|u| u.join("; "));
        let mut kept = skill.clone();
        if inject_withheld.is_some() {
            kept.manifest = without_inject_always(&skill.manifest);
        }
        candidates.replace(
            name,
            Candidate {
                skill: kept,
                unevaluated,
                inject_withheld,
            },
        );
        Ok(())
    }

    /// Hot-loads one skill from its folder, under the same lifecycle as `load_all`.
    pub fn load_single(&self, skill_path: String) -> Task<Result<Option<HotLoaded>, SkillError>> {
        start(self.clone().do_load_single(skill_path))
    }

    async fn do_load_single(self, skill_path: String) -> Result<Option<HotLoaded>, SkillError> {
        let logger = get_logger_safe();
        let inner = self.0.clone();
        let skill_md_path = path::join(&[&skill_path, "SKILL.md"]);
        let read = read_text(&skill_md_path);
        // `await readFile` is answered in a later turn of the loop: what else waits goes on first.
        set_immediate().await;
        let Ok(raw) = read else {
            let _ = logger.warn(
                format!("loadSingle: no SKILL.md at {skill_path}").as_str(),
                None,
            );
            return Ok(None);
        };

        let front = parse_frontmatter(&raw);
        let as_text = |value: &Value| template_string(value, &mut DepthGuard::new(2000));
        let (name, key) = match front.get("name").filter(|v| truthy(v)) {
            Some(value) => {
                let name = as_text(value)?;
                let key = name_key(value, &name);
                (name, key)
            }
            None => {
                let _ = logger.warn(
                    format!("loadSingle: missing name in {skill_md_path}").as_str(),
                    None,
                );
                return Ok(None);
            }
        };

        let existing = inner.state.borrow().entries.get(&key).cloned();
        if let Some(entry) = existing {
            let _ = logger.debug(
                format!("loadSingle: skill \"{name}\" already loaded, skipping").as_str(),
                None,
            );
            return Ok(Some(HotLoaded { entry, tools: None }));
        }

        let written = |key: &str, or: &str| match front.get(key) {
            None | Some(Value::Null | Value::Undefined) => Ok(or.to_owned()),
            Some(value) => as_text(value),
        };
        let manifest = manifest_from(
            &front,
            name.clone(),
            written("version", "1.0.0")?,
            written("description", "")?.as_str().into(),
            false,
        );
        let requires = front
            .get("requires")
            .filter(|v| matches!(v, Value::Object(_) | Value::Array(_)))
            .cloned();

        // The overlay goes on before the gate, the trust check and the import: the module body
        // is what needs the declared environment.
        let config = inner.modules.read_config().await;
        if let Some(env) = env_overrides(&config, &name) {
            inner.state.borrow_mut().injector.inject(&key, &env)?;
        }

        let content = sb_js::trim(&front.content).to_owned();
        let outcome = self
            .hot_load(&key, skill_path, manifest, requires, content)
            .await;
        if outcome.is_err() {
            // Whatever threw must not leave the environment applied behind it.
            inner.state.borrow_mut().injector.restore(&key);
        }
        outcome.map(Some)
    }

    async fn hot_load(
        &self,
        key: &str,
        skill_path: String,
        manifest: SkillManifest,
        requires: Option<Value>,
        content: String,
    ) -> Result<HotLoaded, SkillError> {
        let logger = get_logger_safe();
        let inner = &self.0;
        let name = manifest.name.clone();
        let skill = DiscoveredSkill {
            manifest,
            tier: SkillTier::Workspace,
            path: skill_path.clone(),
            body: None,
        };
        let park = |status: SkillStatus, reason: Option<&str>| {
            self.park_as(key, &skill, status, reason);
            let mut state = inner.state.borrow_mut();
            state.entries_cache = None;
            let entry = state.entries.get(key).cloned();
            entry
                .map(|entry| HotLoaded { entry, tools: None })
                .ok_or_else(|| SkillError::Refused(format!("Skill \"{name}\" was not recorded")))
        };

        let app_config = inner.state.borrow().app_config.clone();
        let gate = inner.modules.check_gates(requires, app_config).await?;
        if !gate.passed {
            return park(SkillStatus::Gated, Some(&gate.reasons.join("; ")));
        }

        // The hot load imports workspace code like `load_all` does, so it needs the same
        // approval. The project is the parent of the skills folder.
        let root = project_of(&skill_path);
        let verdict = start(assess_workspace_skill_trust(
            inner.world.clone(),
            root.clone(),
            skill_path.clone(),
            name.clone(),
            None,
        ))
        .await?;
        if !verdict.trusted {
            let reason = verdict.reason.clone().unwrap_or_default();
            let _ = logger.warn(
                format!("Skill \"{name}\" untrusted: {reason}").as_str(),
                None,
            );
            return park(SkillStatus::Untrusted, Some(&reason));
        }
        let inject_withheld = start(withheld_inject_reason(
            inner.world.clone(),
            skill.clone(),
            root,
            verdict,
        ))
        .await;

        let tools = match inner.modules.load_tools(skill.clone()).await {
            Ok(tools) => tools,
            Err(error) => {
                return park(
                    SkillStatus::Error,
                    Some(&format!("Tool loading failed: {error}")),
                );
            }
        };

        if tools.is_empty() && content.is_empty() {
            let _ = logger.warn(
                format!("Skill \"{name}\" loaded without tools — missing entry point").as_str(),
                None,
            );
            return park(
                SkillStatus::Incomplete,
                Some("No entry point (index.ts/index.js) — skill has no tools or knowledge"),
            );
        }

        let mut registered = Vec::new();
        let registrar = inner.state.borrow().registrar.clone();
        if let Some(registrar) = registrar
            && !tools.is_empty()
        {
            registered = registrar(&tools)?.unwrap_or_default();
        }

        let mut entry = skill.entry(SkillStatus::Active);
        if inject_withheld.is_some() {
            entry.manifest = without_inject_always(&skill.manifest);
        }
        entry.gate_reason = gate
            .unevaluated
            .filter(|u| !u.is_empty())
            .and_then(|u| text(&u.join("; ")));
        entry.inject_withheld = inject_withheld.as_deref().and_then(text);
        entry.body = text(&content);
        {
            let mut state = inner.state.borrow_mut();
            state.entries.replace(key.to_owned(), entry.clone());
            state.entries_cache = None;
        }
        if tools.is_empty() {
            let _ = logger.warn(
                format!("Skill \"{name}\" loaded without tools — missing entry point").as_str(),
                None,
            );
        } else {
            let _ = logger.info(
                format!("Hot-loaded skill \"{name}\" with {} tool(s)", tools.len()).as_str(),
                None,
            );
        }
        // Not stored on the entry: `get_entries` feeds the dashboard and the prompt.
        Ok(HotLoaded {
            entry,
            tools: (!registered.is_empty()).then_some(registered),
        })
    }

    /// All loaded entries, the same list until the next load or dispose.
    pub fn get_entries(&self) -> Rc<Vec<SkillEntry>> {
        let mut state = self.0.state.borrow_mut();
        if let Some(cache) = &state.entries_cache {
            return cache.clone();
        }
        let entries = Rc::new(state.entries.values().cloned().collect::<Vec<_>>());
        state.entries_cache = Some(entries.clone());
        entries
    }

    /// Removes the tools, disposes all skills, restores env and clears.
    pub fn dispose(&self) -> Task<Result<(), SkillError>> {
        start(self.clone().do_dispose())
    }

    async fn do_dispose(self) -> Result<(), SkillError> {
        let inner = self.0.clone();
        let tool_names: Vec<String> = inner
            .registry
            .get_all()
            .iter()
            .flat_map(|p| p.tool_names())
            .collect();
        let remover = inner.state.borrow().remover.clone();
        if let Some(remover) = remover
            && !tool_names.is_empty()
        {
            remover(&tool_names)?;
        }
        start(inner.registry.clone().dispose_all()).await?;

        let mut state = inner.state.borrow_mut();
        let names: Vec<String> = state.entries.keys().cloned().collect();
        for name in names {
            if state.injector.has_snapshot(&name) {
                state.injector.restore(&name);
            }
        }
        state.entries.clear();
        state.entries_cache = None;
        Ok(())
    }
}

fn warn_with_error(message: &str, error: &str) {
    let mut meta = Meta::new();
    meta.insert("error", error);
    let _ = get_logger_safe().warn(message, Some(meta));
}
