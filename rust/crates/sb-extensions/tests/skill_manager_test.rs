//! Port of `src/skills/skill-manager.test.ts`, one test per `it`. The mocked modules are the
//! `SkillCollaborators` of the manager; the registry, the frontmatter parser and the trust store
//! are the real ones.

// Test code may unwrap; not every item of the shared module is used here.
#![allow(clippy::unwrap_used, dead_code)]

mod common;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::future::Future;
use std::rc::Rc;

use async_trait::async_trait;
use common::Sandbox;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::skills::types::{
    SkillConfig, SkillConfigEntry, SkillEntry, SkillInject, SkillManifest, SkillRequirements,
    SkillStatus, SkillTier,
};
use sb_extensions::env::ProcessEnv;
use sb_extensions::error::SkillError;
use sb_extensions::skills::World;
use sb_extensions::skills::skill_gating::GateResult;
use sb_extensions::skills::skill_loader::DiscoveredSkill;
use sb_extensions::skills::skill_manager::{SkillCollaborators, SkillManager};
use sb_extensions::skills::skill_trust::{
    SkillTrustStoreOptions, approve_workspace_skill, approve_workspace_skill_injection,
    open_skill_trust_store,
};
use sb_js::JsString;
use sb_js::json::{Object, Value, parse};
use sb_log::Level;
use sb_rt::Task;

struct Tool(String);

#[async_trait(?Send)]
impl IToolBase for Tool {
    fn name(&self) -> String {
        self.0.clone()
    }
    fn description(&self) -> String {
        format!("Test tool {}", self.0)
    }
    fn input_schema(&self) -> Object {
        Object::new()
    }
    async fn execute(
        &self,
        _input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        Ok(ToolExecutionResult::default())
    }
}

impl ITool for Tool {}

fn make_tool(name: &str) -> Rc<dyn ITool> {
    Rc::new(Tool(name.to_owned()))
}

type Gate = Rc<dyn Fn(Option<&Value>) -> Result<GateResult, SkillError>>;
type Load = Rc<dyn Fn(&DiscoveredSkill) -> Result<Vec<Rc<dyn ITool>>, SkillError>>;

/// The four mocks and what they were called with.
struct Mocks {
    discovered: RefCell<Vec<DiscoveredSkill>>,
    config: RefCell<SkillConfig>,
    gate: RefCell<Gate>,
    load: RefCell<Load>,
    gate_calls: RefCell<Vec<(Option<Value>, Option<Object>)>>,
    loaded: RefCell<Vec<String>>,
}

fn settled<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

impl SkillCollaborators for Mocks {
    fn read_config(&self) -> Task<SkillConfig> {
        settled(self.config.borrow().clone())
    }
    fn discover(
        &self,
        _project_root: Option<String>,
        _extra_dirs: Option<Vec<String>>,
    ) -> Task<Vec<DiscoveredSkill>> {
        settled(self.discovered.borrow().clone())
    }
    fn check_gates(
        &self,
        requires: Option<Value>,
        app_config: Option<Object>,
    ) -> Task<Result<GateResult, SkillError>> {
        self.gate_calls
            .borrow_mut()
            .push((requires.clone(), app_config));
        let gate = self.gate.borrow().clone();
        settled(gate(requires.as_ref()))
    }
    fn load_tools(&self, skill: DiscoveredSkill) -> Task<Result<Vec<Rc<dyn ITool>>, SkillError>> {
        self.loaded.borrow_mut().push(skill.manifest.name.clone());
        let load = self.load.borrow().clone();
        settled(load(&skill))
    }
}

fn passed() -> GateResult {
    GateResult {
        passed: true,
        ..GateResult::default()
    }
}

fn failed(reason: &str) -> GateResult {
    GateResult {
        passed: false,
        reasons: vec![reason.to_owned()],
        unevaluated: None,
    }
}

/// A skills.json entry: name, enabled, env.
type Configured<'a> = (&'a str, bool, &'a [(&'a str, &'a str)]);

struct Fx {
    sandbox: Sandbox,
    mocks: Rc<Mocks>,
}

impl Fx {
    fn new() -> Self {
        let sandbox = Sandbox::new(&Value::Array(Vec::new()));
        let home = format!("{}/home", sandbox.t);
        std::fs::create_dir_all(&home).unwrap();
        sandbox
            .world
            .env
            .set("STRADA_HOME", &format!("{home}/.strada"));
        let mocks = Rc::new(Mocks {
            discovered: RefCell::default(),
            config: RefCell::default(),
            gate: RefCell::new(Rc::new(|_| Ok(passed()))),
            load: RefCell::new(Rc::new(|_| Ok(Vec::new()))),
            gate_calls: RefCell::default(),
            loaded: RefCell::default(),
        });
        Fx { sandbox, mocks }
    }

    fn world(&self) -> World {
        self.sandbox.world.clone()
    }

    fn env(&self) -> Rc<ProcessEnv> {
        self.sandbox.world.env.clone()
    }

    fn manager(&self) -> SkillManager {
        SkillManager::with_collaborators(self.world(), self.mocks.clone())
    }

    fn discovers(&self, skills: Vec<DiscoveredSkill>) {
        *self.mocks.discovered.borrow_mut() = skills;
    }

    fn gates(&self, gate: impl Fn(Option<&Value>) -> Result<GateResult, SkillError> + 'static) {
        *self.mocks.gate.borrow_mut() = Rc::new(gate);
    }

    fn loads(
        &self,
        load: impl Fn(&DiscoveredSkill) -> Result<Vec<Rc<dyn ITool>>, SkillError> + 'static,
    ) {
        *self.mocks.load.borrow_mut() = Rc::new(load);
    }

    fn loads_tools(&self, names: &[&str]) {
        let tools: Vec<_> = names.iter().map(|n| make_tool(n)).collect();
        self.loads(move |_| Ok(tools.clone()));
    }

    fn load_throws(&self, message: &'static str) {
        self.loads(move |_| Err(SkillError::Thrown(message.to_owned())));
    }

    fn configured(&self, entries: &[Configured<'_>]) {
        let entries = entries
            .iter()
            .map(|(name, enabled, env)| {
                let env: Object = env
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), Value::from(*v)))
                    .collect();
                let entry = SkillConfigEntry {
                    enabled: *enabled,
                    env: (!env.is_empty()).then_some(env),
                    ..SkillConfigEntry::default()
                };
                ((*name).to_owned(), entry)
            })
            .collect();
        *self.mocks.config.borrow_mut() = SkillConfig {
            entries,
            ..SkillConfig::default()
        };
    }

    /// The names whose tools were asked for.
    fn loaded(&self) -> Vec<String> {
        self.mocks.loaded.borrow().clone()
    }

    fn in_dir(&self, rel: &str) -> String {
        sb_js::path::join(&[&self.sandbox.t, rel])
    }
}

fn trial<F: Future<Output = ()> + 'static>(body: impl FnOnce(Rc<Fx>) -> F) {
    let fx = Rc::new(Fx::new());
    sb_rt::run(body(fx)).unwrap();
}

fn skill_at(name: &str, tier: SkillTier, path: &str, requires: Option<&str>) -> DiscoveredSkill {
    let mut read_from = Object::new();
    read_from.insert("capabilities", vec![Value::from("test")]);
    let requires = requires.map(|json| parse(json).unwrap());
    let typed = requires.as_ref().map(|value| {
        let list = |key: &str| {
            value.get(key).and_then(Value::as_array).map(|items| {
                items
                    .iter()
                    .filter_map(|v| v.as_str().map(JsString::to_string_lossy))
                    .collect()
            })
        };
        SkillRequirements {
            bins: list("bins"),
            env: list("env"),
            config: list("config"),
            skills: list("skills"),
        }
    });
    if let Some(requires) = requires {
        read_from.insert("requires", requires);
    }
    DiscoveredSkill {
        manifest: SkillManifest {
            name: name.to_owned(),
            version: "1.0.0".to_owned(),
            description: format!("{name} skill").as_str().into(),
            author: None,
            homepage: None,
            requires: typed,
            capabilities: Some(vec!["test".to_owned()]),
            inject: None,
            triggers: None,
            read_from,
        },
        tier,
        path: path.to_owned(),
        body: None,
    }
}

fn make_skill(name: &str) -> DiscoveredSkill {
    skill_at(
        name,
        SkillTier::Bundled,
        &format!("/mock/skills/{name}"),
        None,
    )
}

fn tiered(name: &str, tier: SkillTier) -> DiscoveredSkill {
    skill_at(name, tier, &format!("/mock/skills/{name}"), None)
}

fn requiring(name: &str, requires: &str) -> DiscoveredSkill {
    skill_at(
        name,
        SkillTier::Bundled,
        &format!("/mock/skills/{name}"),
        Some(requires),
    )
}

fn dep(name: &str, skills: &[&str]) -> DiscoveredSkill {
    let list: Vec<String> = skills.iter().map(|s| format!("\"{s}\"")).collect();
    requiring(name, &format!("{{\"skills\":[{}]}}", list.join(",")))
}

fn by_name(entries: &[SkillEntry], name: &str) -> SkillEntry {
    entries
        .iter()
        .find(|e| e.manifest.name == name)
        .unwrap()
        .clone()
}

fn statuses(entries: &[SkillEntry]) -> BTreeMap<String, SkillStatus> {
    entries
        .iter()
        .map(|e| (e.manifest.name.clone(), e.status))
        .collect()
}

fn named(pairs: &[(&str, SkillStatus)]) -> BTreeMap<String, SkillStatus> {
    pairs.iter().map(|(n, s)| ((*n).to_owned(), *s)).collect()
}

fn text(value: Option<&JsString>) -> String {
    value.unwrap().to_string_lossy()
}

#[track_caller]
fn has(value: Option<&JsString>, part: &str) {
    let value = text(value);
    assert!(value.contains(part), "{value:?} lacks {part:?}");
}

fn names_of(tools: &[Rc<dyn ITool>]) -> Vec<String> {
    tools.iter().map(|t| t.name()).collect()
}

/// A registrar that keeps the names it was given.
fn recording(manager: &SkillManager) -> Rc<RefCell<Vec<String>>> {
    let registered: Rc<RefCell<Vec<String>>> = Rc::default();
    let kept = registered.clone();
    manager.set_tool_registrar(
        Rc::new(move |tools: &[Rc<dyn ITool>]| {
            kept.borrow_mut().extend(names_of(tools));
            Ok(None)
        }),
        Rc::new(|_| Ok(())),
    );
    registered
}

fn quiet_registrar(manager: &SkillManager) {
    recording(manager);
}

async fn load_all(manager: &SkillManager) -> Vec<SkillEntry> {
    manager.load_all(None, None).await.unwrap()
}

async fn load_single(
    manager: &SkillManager,
    path: &str,
) -> Option<sb_extensions::skills::skill_manager::HotLoaded> {
    manager.load_single(path.to_owned()).await.unwrap()
}

async fn hot(fx: &Fx, path: &str) -> SkillEntry {
    load_single(&fx.manager(), path).await.unwrap().entry
}

// ---- loadAll ---------------------------------------------------------------

#[test]
fn loads_skills_and_marks_them_active() {
    trial(|fx| async move {
        fx.discovers(vec![make_skill("alpha")]);
        fx.loads_tools(&["do_stuff"]);
        let mgr = fx.manager();
        let registered = recording(&mgr);

        let entries = load_all(&mgr).await;

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].status, SkillStatus::Active);
        assert_eq!(entries[0].manifest.name, "alpha");
        assert_eq!(*registered.borrow(), ["do_stuff"]);
    });
}

#[test]
fn skips_disabled_skills() {
    trial(|fx| async move {
        fx.discovers(vec![make_skill("disabled-one")]);
        fx.configured(&[("disabled-one", false, &[])]);

        let entries = load_all(&fx.manager()).await;

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].status, SkillStatus::Disabled);
        assert!(fx.loaded().is_empty());
    });
}

#[test]
fn keeps_managed_skills_disabled_while_skills_json_is_unreadable() {
    let log = sb_replay::TempDir::new().unwrap();
    sb_log::logger::create_logger("debug", &log.join("log")).unwrap();
    // The process's logger outlives this test.
    std::mem::forget(log);
    trial(|fx| async move {
        fx.discovers(vec![
            tiered("third-party", SkillTier::Managed),
            tiered("shipped", SkillTier::Bundled),
        ]);
        fx.mocks.config.borrow_mut().unreadable =
            Some("invalid JSON: Unexpected end of JSON input".into());

        let entries = load_all(&fx.manager()).await;

        let third = by_name(&entries, "third-party");
        assert_eq!(third.status, SkillStatus::Disabled);
        has(third.gate_reason.as_ref(), "skills.json could not be read");
        assert_eq!(by_name(&entries, "shipped").status, SkillStatus::Active);
        assert_eq!(fx.loaded().len(), 1);
        assert!(sb_log::logger::get_log_ring_buffer().iter().any(|line| {
            line.level.name() == Level::Error.name()
                && line
                    .message
                    .to_string_lossy()
                    .contains("managed skills stay disabled")
        }));
    });
}

#[test]
fn marks_gated_skills_with_reasons() {
    trial(|fx| async move {
        fx.discovers(vec![requiring(
            "gated-one",
            "{\"bins\":[\"nonexistent-bin\"]}",
        )]);
        fx.gates(|_| Ok(failed("Required binary not found: nonexistent-bin")));

        let entries = load_all(&fx.manager()).await;

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].status, SkillStatus::Gated);
        has(entries[0].gate_reason.as_ref(), "nonexistent-bin");
        assert!(fx.loaded().is_empty());
    });
}

#[test]
fn threads_the_app_config_into_every_gate_check() {
    trial(|fx| async move {
        fx.discovers(vec![requiring(
            "cfg-skill",
            "{\"config\":[\"unityProjectPath\"]}",
        )]);
        let app_config: Object = [("unityProjectPath".to_owned(), Value::from("/proj"))]
            .into_iter()
            .collect();
        let mgr = fx.manager();
        mgr.set_app_config(Some(app_config.clone()));
        load_all(&mgr).await;

        let calls = fx.mocks.gate_calls.borrow();
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].0,
            Some(parse("{\"config\":[\"unityProjectPath\"]}").unwrap())
        );
        assert_eq!(calls[0].1, Some(app_config));
    });
}

#[test]
fn surfaces_an_unevaluated_gate_on_the_active_entry() {
    trial(|fx| async move {
        fx.discovers(vec![requiring(
            "cfg-skill",
            "{\"config\":[\"llm.apiKey\"]}",
        )]);
        fx.gates(|_| {
            Ok(GateResult {
                unevaluated: Some(vec![
                    "Config gate not evaluated (no config object supplied): llm.apiKey".to_owned(),
                ]),
                ..passed()
            })
        });

        let entries = load_all(&fx.manager()).await;

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].status, SkillStatus::Active);
        has(entries[0].gate_reason.as_ref(), "not evaluated");
        has(entries[0].gate_reason.as_ref(), "llm.apiKey");
        assert_eq!(fx.loaded().len(), 1);
    });
}

#[test]
fn marks_error_if_loading_tools_throws() {
    trial(|fx| async move {
        fx.discovers(vec![make_skill("broken")]);
        fx.load_throws("Module not found");

        let entries = load_all(&fx.manager()).await;

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].status, SkillStatus::Error);
        has(entries[0].gate_reason.as_ref(), "Module not found");
    });
}

#[test]
fn handles_multiple_skills_with_mixed_statuses() {
    trial(|fx| async move {
        fx.configured(&[("disabled-skill", false, &[])]);
        fx.gates(|requires| {
            Ok(match requires {
                None => passed(),
                Some(_) => failed("missing"),
            })
        });
        fx.loads_tools(&["tool_a"]);
        fx.discovers(vec![
            make_skill("active-skill"),
            make_skill("disabled-skill"),
            requiring("gated-skill", "{\"bins\":[\"missing\"]}"),
        ]);
        let mgr = fx.manager();
        quiet_registrar(&mgr);
        let entries = load_all(&mgr).await;

        assert_eq!(entries.len(), 3);
        for wanted in [
            SkillStatus::Active,
            SkillStatus::Disabled,
            SkillStatus::Gated,
        ] {
            assert!(entries.iter().any(|e| e.status == wanted), "{entries:?}");
        }
    });
}

// ---- getEntries / dispose ---------------------------------------------------

#[test]
fn returns_all_entries_after_load_all() {
    trial(|fx| async move {
        fx.discovers(vec![make_skill("foo"), make_skill("bar")]);
        let mgr = fx.manager();
        load_all(&mgr).await;
        assert_eq!(mgr.get_entries().len(), 2);
    });
}

#[test]
fn dispose_clears_entries_and_restores_env() {
    trial(|fx| async move {
        fx.discovers(vec![make_skill("cleanup-test")]);
        fx.loads_tools(&["t1"]);
        fx.configured(&[("cleanup-test", true, &[("CLEANUP_VAR", "val")])]);
        let mgr = fx.manager();
        quiet_registrar(&mgr);
        load_all(&mgr).await;

        assert_eq!(mgr.get_entries().len(), 1);
        assert_eq!(fx.env().get("CLEANUP_VAR").as_deref(), Some("val"));

        mgr.dispose().await.unwrap();

        assert_eq!(mgr.get_entries().len(), 0);
        assert_eq!(fx.env().get("CLEANUP_VAR"), None);
    });
}

// ---- requires.skills preflight ----------------------------------------------

#[test]
fn a_requires_b_both_active_in_either_order() {
    trial(|fx| async move {
        for order in [
            vec![dep("A", &["B"]), make_skill("B")],
            vec![make_skill("B"), dep("A", &["B"])],
        ] {
            let written: Vec<String> = order.iter().map(|s| s.manifest.name.clone()).collect();
            fx.discovers(order);
            let mgr = fx.manager();
            let entries = load_all(&mgr).await;
            assert_eq!(
                statuses(&entries),
                named(&[("A", SkillStatus::Active), ("B", SkillStatus::Active)]),
                "order {written:?}"
            );
            mgr.dispose().await.unwrap();
        }
    });
}

#[test]
fn a_missing_dependency_gates_its_skill_only() {
    trial(|fx| async move {
        fx.discovers(vec![dep("A", &["Missing"]), make_skill("C")]);
        fx.loads_tools(&["t"]);
        let mgr = fx.manager();
        let registered = recording(&mgr);

        let entries = load_all(&mgr).await;
        let a = by_name(&entries, "A");
        assert_eq!(a.status, SkillStatus::Gated);
        has(a.gate_reason.as_ref(), "Missing");
        has(a.gate_reason.as_ref(), "not discovered");
        assert_eq!(by_name(&entries, "C").status, SkillStatus::Active);
        // C's initialize() ran, so the batch was not aborted.
        assert_eq!(*registered.borrow(), ["t"]);
        // A's tools were never imported.
        assert_eq!(fx.loaded(), ["C"]);
    });
}

#[test]
fn a_gated_or_disabled_dependency_poisons_dependents() {
    trial(|fx| async move {
        fx.discovers(vec![
            dep("A", &["B"]),
            dep("B", &["Off"]),
            make_skill("Off"),
            make_skill("C"),
        ]);
        fx.configured(&[("Off", false, &[])]);
        let entries = load_all(&fx.manager()).await;
        assert_eq!(by_name(&entries, "Off").status, SkillStatus::Disabled);
        let b = by_name(&entries, "B");
        assert_eq!(b.status, SkillStatus::Gated);
        has(b.gate_reason.as_ref(), "\"Off\" is disabled");
        let a = by_name(&entries, "A");
        assert_eq!(a.status, SkillStatus::Gated);
        has(a.gate_reason.as_ref(), "\"B\" is gated");
        assert_eq!(by_name(&entries, "C").status, SkillStatus::Active);
    });
}

#[test]
fn a_cycle_is_gated_and_the_rest_active() {
    trial(|fx| async move {
        fx.discovers(vec![dep("A", &["B"]), dep("B", &["A"]), make_skill("C")]);
        let entries = load_all(&fx.manager()).await;
        for name in ["A", "B"] {
            let entry = by_name(&entries, name);
            assert_eq!(entry.status, SkillStatus::Gated);
            let reason = text(entry.gate_reason.as_ref());
            assert!(reason.to_lowercase().contains("cycle"), "{reason}");
        }
        assert_eq!(by_name(&entries, "C").status, SkillStatus::Active);
        assert_eq!(fx.loaded(), ["C"]);
    });
}

#[test]
fn a_throwing_initialize_ends_error_never_active() {
    trial(|fx| async move {
        fx.discovers(vec![make_skill("boom"), make_skill("fine")]);
        fx.loads(|skill| Ok(vec![make_tool(&format!("{}_t", skill.manifest.name))]));
        let mgr = fx.manager();
        mgr.set_tool_registrar(
            Rc::new(|tools: &[Rc<dyn ITool>]| {
                if tools.iter().any(|t| t.name() == "boom_t") {
                    return Err(SkillError::Thrown("registrar exploded".to_owned()));
                }
                Ok(None)
            }),
            Rc::new(|_| Ok(())),
        );

        let entries = load_all(&mgr).await;
        let boom = by_name(&entries, "boom");
        assert_eq!(boom.status, SkillStatus::Error);
        has(boom.gate_reason.as_ref(), "registrar exploded");
        assert_eq!(by_name(&entries, "fine").status, SkillStatus::Active);
    });
}

#[test]
fn does_not_hand_requires_skills_to_the_gates() {
    trial(|fx| async move {
        fx.discovers(vec![
            requiring("A", "{\"skills\":[\"B\"],\"env\":[\"X_ENV\"]}"),
            make_skill("B"),
        ]);
        load_all(&fx.manager()).await;
        let calls = fx.mocks.gate_calls.borrow();
        let call = calls.iter().find(|c| c.0.is_some()).unwrap();
        assert_eq!(call.0, Some(parse("{\"env\":[\"X_ENV\"]}").unwrap()));
    });
}

// ---- env injection order ----------------------------------------------------

const GATE_KEY: &str = "SKILL_MGR_TEST_GATE_VAR";

#[test]
fn a_gate_reads_the_configured_env_and_a_gated_skill_restores_it() {
    trial(|fx| async move {
        fx.discovers(vec![
            requiring("needs-env", &format!("{{\"env\":[\"{GATE_KEY}\"]}}")),
            requiring("gated-env", "{\"bins\":[\"nope\"]}"),
        ]);
        fx.configured(&[
            ("needs-env", true, &[(GATE_KEY, "from-user-config")]),
            (
                "gated-env",
                true,
                &[("GATED_ENV_LEFTOVER", "should-not-survive")],
            ),
        ]);
        // Real env gate semantics for the first skill: pass iff the var is set at check time.
        let seen: Rc<RefCell<BTreeMap<String, Option<String>>>> = Rc::default();
        let kept = seen.clone();
        let env = fx.env();
        fx.gates(move |requires| {
            let list = |key: &str| {
                requires
                    .and_then(|r| r.get(key))
                    .and_then(Value::as_array)
                    .map(|items| common::text(&items[0]))
            };
            if let Some(key) = list("env") {
                let value = env.get(&key);
                kept.borrow_mut().insert(key.clone(), value.clone());
                return Ok(match value {
                    Some(v) if !v.is_empty() => passed(),
                    _ => failed(&format!("Required environment variable not set: {key}")),
                });
            }
            if list("bins").is_some() {
                return Ok(failed("Required binary not found: nope"));
            }
            Ok(passed())
        });

        let mgr = fx.manager();
        let entries = load_all(&mgr).await;
        assert_eq!(
            seen.borrow().get(GATE_KEY),
            Some(&Some("from-user-config".to_owned()))
        );
        assert_eq!(by_name(&entries, "needs-env").status, SkillStatus::Active);
        assert_eq!(fx.env().get(GATE_KEY).as_deref(), Some("from-user-config"));
        assert_eq!(by_name(&entries, "gated-env").status, SkillStatus::Gated);
        assert_eq!(fx.env().get("GATED_ENV_LEFTOVER"), None);
        mgr.dispose().await.unwrap();
        assert_eq!(fx.env().get(GATE_KEY), None);
    });
}

#[test]
fn rolls_env_back_for_parked_and_failed_skills() {
    trial(|fx| async move {
        fx.discovers(vec![
            requiring("dep-gated", "{\"skills\":[\"Missing\"]}"),
            make_skill("init-fails"),
        ]);
        fx.configured(&[
            ("dep-gated", true, &[("DEP_GATED_ENV", "1")]),
            ("init-fails", true, &[("INIT_FAILS_ENV", "1")]),
        ]);
        fx.loads_tools(&["t"]);
        let mgr = fx.manager();
        mgr.set_tool_registrar(
            Rc::new(|_: &[Rc<dyn ITool>]| Err(SkillError::Thrown("nope".to_owned()))),
            Rc::new(|_| Ok(())),
        );
        let entries = load_all(&mgr).await;
        assert_eq!(
            statuses(&entries),
            named(&[
                ("dep-gated", SkillStatus::Gated),
                ("init-fails", SkillStatus::Error)
            ])
        );
        assert_eq!(fx.env().get("DEP_GATED_ENV"), None);
        assert_eq!(fx.env().get("INIT_FAILS_ENV"), None);
    });
}

// ---- env injection order on hot-load ----------------------------------------

const HOT_KEY: &str = "SKILL_HOTLOAD_TEST_VAR";
const OTHER: &str = "SKILL_HOTLOAD_LEFTOVER";

fn write(path: &str, content: &str) {
    std::fs::create_dir_all(std::path::Path::new(path).parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

/// A skill folder under `dir` with the SKILL.md given by its lines.
fn write_skill_md(dir: &str, lines: &[&str]) -> String {
    write(&format!("{dir}/SKILL.md"), &lines.join("\n"));
    dir.to_owned()
}

/// A hot-loadable skill directory. `index_js` makes it executable workspace code.
fn write_hot_skill(fx: &Fx, name: &str, body: &str, index_js: Option<&str>) -> String {
    let dir = fx.in_dir(&format!("work/skills/{name}"));
    write_skill_md(
        &dir,
        &[
            "---",
            &format!("name: {name}"),
            "version: 1.0.0",
            &format!("description: {name}"),
            "---",
            "",
            body,
        ],
    );
    if let Some(index_js) = index_js {
        write(&format!("{dir}/index.js"), index_js);
    }
    dir
}

#[test]
fn the_declared_env_is_in_place_for_the_gate_and_the_import() {
    trial(|fx| async move {
        let dir = write_hot_skill(&fx, "hot", "# body", None);
        fx.configured(&[("hot", true, &[(HOT_KEY, "from-user-config")])]);
        let seen: Rc<RefCell<BTreeMap<&str, Option<String>>>> = Rc::default();
        let (kept, env) = (seen.clone(), fx.env());
        fx.gates(move |_| {
            kept.borrow_mut().insert("gate", env.get(HOT_KEY));
            Ok(passed())
        });
        let (kept, env) = (seen.clone(), fx.env());
        fx.loads(move |_| {
            // Stands in for the skill's module body, which runs inside this call.
            kept.borrow_mut().insert("import", env.get(HOT_KEY));
            Ok(vec![make_tool("t")])
        });

        let entry = hot(&fx, &dir).await;
        assert_eq!(entry.status, SkillStatus::Active);
        let wanted = Some("from-user-config".to_owned());
        assert_eq!(seen.borrow().get("gate"), Some(&wanted));
        assert_eq!(seen.borrow().get("import"), Some(&wanted));
        assert_eq!(fx.env().get(HOT_KEY), wanted);
    });
}

#[test]
fn every_hot_load_that_does_not_end_active_takes_its_env_off() {
    trial(|fx| async move {
        fx.configured(&[
            ("hot-gated", true, &[(OTHER, "gated")]),
            ("hot-broken", true, &[(OTHER, "broken")]),
            ("hot-empty", true, &[(OTHER, "empty")]),
            ("hot-throws", true, &[(OTHER, "throws")]),
        ]);

        // gated
        let gated = write_hot_skill(&fx, "hot-gated", "# body", None);
        fx.gates(|_| Ok(failed("Required binary not found: nope")));
        assert_eq!(hot(&fx, &gated).await.status, SkillStatus::Gated);
        assert_eq!(fx.env().get(OTHER), None);

        // a throwing import
        fx.gates(|_| Ok(passed()));
        let broken = write_hot_skill(&fx, "hot-broken", "# body", None);
        fx.load_throws("Cannot find module './index.js'");
        assert_eq!(hot(&fx, &broken).await.status, SkillStatus::Error);
        assert_eq!(fx.env().get(OTHER), None);

        // no tools and no knowledge
        let empty = write_hot_skill(&fx, "hot-empty", "", None);
        fx.loads(|_| Ok(Vec::new()));
        assert_eq!(hot(&fx, &empty).await.status, SkillStatus::Incomplete);
        assert_eq!(fx.env().get(OTHER), None);

        // a gate that throws must not leave the overlay behind either
        let throws = write_hot_skill(&fx, "hot-throws", "# body", None);
        fx.gates(|_| Err(SkillError::Thrown("gate exploded".to_owned())));
        let error = fx.manager().load_single(throws).await.err().unwrap();
        assert!(error.to_string().contains("gate exploded"), "{error}");
        assert_eq!(fx.env().get(OTHER), None);
    });
}

#[test]
fn an_untrusted_skills_env_is_gone_before_any_import() {
    trial(|fx| async move {
        let dir = write_hot_skill(
            &fx,
            "hot-untrusted",
            "# body",
            Some("export const tools = [];\n"),
        );
        fx.configured(&[("hot-untrusted", true, &[(OTHER, "untrusted")])]);
        let entry = hot(&fx, &dir).await;
        assert_eq!(entry.status, SkillStatus::Untrusted);
        assert!(fx.loaded().is_empty());
        assert_eq!(fx.env().get(OTHER), None);
    });
}

// ---- env rollback across skills ---------------------------------------------

#[test]
fn parking_a_leaves_the_shared_var_at_bs_value() {
    const KEY: &str = "SKILL_MGR_TEST_SHARED_VAR";
    trial(|fx| async move {
        fx.env().set(KEY, "original");
        fx.discovers(vec![
            requiring("A", "{\"skills\":[\"Missing\"]}"),
            make_skill("B"),
        ]);
        fx.configured(&[("A", true, &[(KEY, "a")]), ("B", true, &[(KEY, "b")])]);
        let mgr = fx.manager();
        let entries = load_all(&mgr).await;
        assert_eq!(
            statuses(&entries),
            named(&[("A", SkillStatus::Gated), ("B", SkillStatus::Active)])
        );
        assert_eq!(fx.env().get(KEY).as_deref(), Some("b"));
        mgr.dispose().await.unwrap();
        assert_eq!(fx.env().get(KEY).as_deref(), Some("original"));
    });
}

// ---- malformed requires.skills ----------------------------------------------

#[test]
fn a_scalar_requires_skills_is_gated_alone() {
    trial(|fx| async move {
        fx.discovers(vec![
            requiring("scalar", "{\"skills\":\"missing\"}"),
            make_skill("ok-dep"),
            dep("ok", &["ok-dep"]),
            dep("needs-scalar", &["scalar"]),
        ]);
        let entries = load_all(&fx.manager()).await;
        let scalar = by_name(&entries, "scalar");
        assert_eq!(scalar.status, SkillStatus::Gated);
        has(
            scalar.gate_reason.as_ref(),
            "requires.skills must be an array",
        );
        assert_eq!(by_name(&entries, "ok-dep").status, SkillStatus::Active);
        assert_eq!(by_name(&entries, "ok").status, SkillStatus::Active);
        let needs = by_name(&entries, "needs-scalar");
        assert_eq!(needs.status, SkillStatus::Gated);
        has(needs.gate_reason.as_ref(), "\"scalar\" is gated");
        let never = (Some(parse("{\"skills\":\"missing\"}").unwrap()), None);
        assert!(!fx.mocks.gate_calls.borrow().contains(&never));
    });
}

#[test]
fn an_array_holding_a_non_string_is_malformed_too() {
    trial(|fx| async move {
        fx.discovers(vec![
            requiring("mixed", "{\"skills\":[\"ok\",42]}"),
            make_skill("ok"),
        ]);
        let entries = load_all(&fx.manager()).await;
        let mixed = by_name(&entries, "mixed");
        assert_eq!(mixed.status, SkillStatus::Gated);
        has(
            mixed.gate_reason.as_ref(),
            "requires.skills must be an array",
        );
        assert_eq!(by_name(&entries, "ok").status, SkillStatus::Active);
    });
}

// ---- workspace trust --------------------------------------------------------

struct Project(String);

impl Project {
    fn of(fx: &Fx) -> Self {
        let root = fx.in_dir("proj");
        std::fs::create_dir_all(&root).unwrap();
        Project(root)
    }

    fn skill(&self, name: &str, index_js: &str) -> DiscoveredSkill {
        let dir = format!("{}/skills/{name}", self.0);
        write(
            &format!("{dir}/SKILL.md"),
            &format!("---\nname: {name}\nversion: 1.0.0\ndescription: ws\n---\n"),
        );
        write(&format!("{dir}/index.js"), index_js);
        skill_at(name, SkillTier::Workspace, &dir, None)
    }

    async fn load_all(&self, fx: &Fx) -> Vec<SkillEntry> {
        fx.manager()
            .load_all(Some(self.0.clone()), None)
            .await
            .unwrap()
    }
}

#[test]
fn untrusted_until_approved_and_again_once_edited() {
    trial(|fx| async move {
        let project = Project::of(&fx);
        let skill = project.skill("ws", "export const tools = [];\n");
        fx.discovers(vec![skill.clone()]);

        // A record planted INSIDE the project must not count.
        write(
            &format!("{}/.strada/trusted-skills.json", project.0),
            &format!(
                "{{\"version\":1,\"projects\":{{\"{}\":{{\"skills/ws\":{{\"sha256\":\"x\",\"approvedAtIso\":\"\"}}}}}}}}",
                project.0
            ),
        );

        let entries = project.load_all(&fx).await;
        assert_eq!(entries[0].status, SkillStatus::Untrusted);
        has(entries[0].gate_reason.as_ref(), "strada skill trust ws");
        assert!(fx.loaded().is_empty());

        let approval =
            approve_workspace_skill(fx.world(), project.0.clone(), skill.path.clone(), None)
                .await
                .unwrap();
        let store = open_skill_trust_store(&fx.world(), SkillTrustStoreOptions::default()).unwrap();
        assert_eq!(store.path, fx.in_dir("home/.strada/trusted-skills.db"));
        let approved = store.list(&approval.project_id).unwrap();
        let keys: Vec<&str> = approved.iter().map(|e| e.skill_key.as_str()).collect();
        assert_eq!(keys, ["skills/ws"]);
        let sha = &approved[0].record.sha256;
        assert_eq!(sha.chars().count(), 64);
        assert!(sha.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
        store.close().unwrap();

        let entries = project.load_all(&fx).await;
        assert_eq!(entries[0].status, SkillStatus::Active);
        assert_eq!(fx.loaded().len(), 1);

        write(
            &format!("{}/index.js", skill.path),
            "export const tools = []; /* changed */\n",
        );
        let entries = project.load_all(&fx).await;
        assert_eq!(entries[0].status, SkillStatus::Untrusted);
        has(entries[0].gate_reason.as_ref(), "changed since approval");
        assert_eq!(fx.loaded().len(), 1);
    });
}

#[test]
fn bundled_managed_and_extra_need_no_trust_record() {
    trial(|fx| async move {
        let project = Project::of(&fx);
        fx.discovers(vec![
            tiered("b", SkillTier::Bundled),
            tiered("m", SkillTier::Managed),
            tiered("x", SkillTier::Extra),
        ]);
        let entries = project.load_all(&fx).await;
        let found: Vec<SkillStatus> = entries.iter().map(|e| e.status).collect();
        assert_eq!(found, [SkillStatus::Active; 3]);
    });
}

#[test]
fn an_untrusted_skills_dependents_are_gated() {
    trial(|fx| async move {
        let project = Project::of(&fx);
        let ws = project.skill("ws", "export const tools = [];\n");
        fx.discovers(vec![ws, dep("needs-ws", &["ws"])]);
        let entries = project.load_all(&fx).await;
        assert_eq!(by_name(&entries, "ws").status, SkillStatus::Untrusted);
        let needs = by_name(&entries, "needs-ws");
        assert_eq!(needs.status, SkillStatus::Gated);
        has(needs.gate_reason.as_ref(), "\"ws\" is untrusted");
        assert!(fx.loaded().is_empty());
    });
}

#[test]
fn load_single_applies_the_trust_rule() {
    trial(|fx| async move {
        let project = Project::of(&fx);
        let ws = project.skill("hot", "export const tools = [];\n");
        assert_eq!(hot(&fx, &ws.path).await.status, SkillStatus::Untrusted);
        assert!(fx.loaded().is_empty());
    });
}

// ---- loadSingle -------------------------------------------------------------

#[test]
fn load_single_of_a_missing_path_is_null() {
    trial(|fx| async move {
        assert!(
            load_single(&fx.manager(), "/non/existent/path")
                .await
                .is_none()
        );
    });
}

#[test]
fn hot_load_carries_inject_and_triggers() {
    trial(|fx| async move {
        let root = fx.in_dir("work");
        let dir = write_skill_md(
            &format!("{root}/skills/deploy-notes"),
            &[
                "---",
                "name: deploy-notes",
                "version: 1.0.0",
                "description: deploy know-how",
                "inject: always",
                "triggers: [deploy, release]",
                "---",
                "",
                "# Deploy",
            ],
        );
        let triggers = Some(vec![JsString::from("deploy"), JsString::from("release")]);

        let unapproved = hot(&fx, &dir).await;
        assert_eq!(unapproved.status, SkillStatus::Active);
        assert_eq!(unapproved.manifest.inject, None);
        has(
            unapproved.inject_withheld.as_ref(),
            "strada skill trust deploy-notes",
        );
        assert_eq!(unapproved.manifest.triggers, triggers);

        approve_workspace_skill_injection(fx.world(), root, dir.clone(), None)
            .await
            .unwrap();
        let entry = hot(&fx, &dir).await;
        assert_eq!(entry.manifest.inject, Some(SkillInject::Always));
        assert_eq!(entry.inject_withheld, None);
        assert_eq!(entry.manifest.triggers, triggers);
    });
}

fn plain_skill(fx: &Fx, name: &str, description: &str, body: &str) -> String {
    write_skill_md(
        &fx.in_dir(&format!("work/{name}")),
        &[
            "---",
            &format!("name: {name}"),
            "version: 1.0.0",
            &format!("description: {description}"),
            "---",
            "",
            body,
        ],
    )
}

#[test]
fn load_single_loads_a_valid_skill_md() {
    trial(|fx| async move {
        let dir = plain_skill(
            &fx,
            "my-skill",
            "A test skill for loadSingle",
            "# My Skill Content",
        );
        let entry = hot(&fx, &dir).await;
        assert_eq!(entry.manifest.name, "my-skill");
        // 0 tools but has body content → "active" (knowledge-only skill)
        assert_eq!(entry.status, SkillStatus::Active);
        assert_eq!(entry.body, Some("# My Skill Content".into()));
        assert_eq!(entry.tier, SkillTier::Workspace);
        assert_eq!(entry.path, dir);
    });
}

#[test]
fn load_single_returns_the_existing_entry_without_reloading() {
    trial(|fx| async move {
        let dir = plain_skill(
            &fx,
            "already-loaded",
            "Already loaded skill",
            "Content here.",
        );
        fx.loads_tools(&["some_tool"]);
        let mgr = fx.manager();
        quiet_registrar(&mgr);

        let first = load_single(&mgr, &dir).await.unwrap();
        assert_eq!(first.entry.status, SkillStatus::Active);
        let after_first = fx.loaded().len();

        let second = load_single(&mgr, &dir).await.unwrap();
        assert_eq!(second.entry.manifest.name, "already-loaded");
        assert_eq!(fx.loaded().len(), after_first);
    });
}

#[test]
fn load_single_hands_back_the_tools_the_registrar_took() {
    trial(|fx| async move {
        let dir = plain_skill(&fx, "two-tools", "two tools", "Body.");
        let taken = make_tool("tint_sprite");
        // The registry already holds this name; the skill's copy is not what it resolves.
        let refused = make_tool("file_read");
        let both = vec![taken.clone(), refused.clone()];
        fx.loads(move |_| Ok(both.clone()));

        let mgr = fx.manager();
        mgr.set_tool_registrar(
            Rc::new(move |tools: &[Rc<dyn ITool>]| {
                Ok(Some(
                    tools
                        .iter()
                        .filter(|t| !Rc::ptr_eq(t, &refused))
                        .cloned()
                        .collect(),
                ))
            }),
            Rc::new(|_| Ok(())),
        );

        let first = load_single(&mgr, &dir).await.unwrap();
        assert_eq!(first.entry.status, SkillStatus::Active);
        let tools = first.tools.unwrap();
        assert_eq!(tools.len(), 1);
        assert!(Rc::ptr_eq(&tools[0], &taken));
        // Not stored on the entry: an entry has these members and no other.
        let SkillEntry {
            manifest,
            status: _,
            tier: _,
            path: _,
            gate_reason: _,
            inject_withheld: _,
            body: _,
        } = by_name(&mgr.get_entries(), "two-tools");
        assert_eq!(manifest.name, "two-tools");
        // Nothing new was registered by a second call for the same name.
        assert!(load_single(&mgr, &dir).await.unwrap().tools.is_none());
    });
}

#[test]
fn load_single_of_a_skill_md_without_a_name_is_null() {
    trial(|fx| async move {
        let dir = write_skill_md(
            &fx.in_dir("work/no-name"),
            &[
                "---",
                "version: 1.0.0",
                "description: Missing name field",
                "---",
                "",
                "Content without name.",
            ],
        );
        assert!(load_single(&fx.manager(), &dir).await.is_none());
    });
}

#[test]
fn load_single_returns_an_error_entry_when_loading_throws() {
    trial(|fx| async move {
        let dir = plain_skill(
            &fx,
            "broken-skill",
            "Skill with broken tools",
            "Content here.",
        );
        fx.load_throws("Cannot find module './index.js'");
        let entry = hot(&fx, &dir).await;
        assert_eq!(entry.status, SkillStatus::Error);
        has(entry.gate_reason.as_ref(), "Cannot find module");
    });
}
