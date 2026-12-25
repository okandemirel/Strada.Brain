//! `src/plugins/registry.test.ts`: the plugin execution boundary (plugins run in the host's own
//! thread and nothing restricts them) and dependency-ordered initialization.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::thread::ThreadId;

use sb_extensions::error::SkillError;
use sb_extensions::plugins::registry::{
    Plugin, PluginMetadata, PluginRegistry, partition_dependency_graph,
};
use sb_js::json::Value;
use sb_rt::Task;

type Hook = Box<dyn Fn() -> Result<(), SkillError>>;

struct Probe {
    metadata: PluginMetadata,
    on_init: Hook,
    on_dispose: Hook,
}

fn done(result: Result<(), SkillError>) -> Task<Result<(), SkillError>> {
    let task = Task::pending();
    task.settle(result);
    task
}

impl Plugin for Probe {
    fn metadata(&self) -> &PluginMetadata {
        &self.metadata
    }
    fn initialize(&self) -> Task<Result<(), SkillError>> {
        done((self.on_init)())
    }
    fn dispose(&self) -> Task<Result<(), SkillError>> {
        done((self.on_dispose)())
    }
}

fn probe(name: &str, on_init: impl Fn() + 'static) -> Probe {
    Probe {
        metadata: PluginMetadata {
            name: name.to_owned(),
            version: "1.0.0".to_owned(),
            description: format!("test plugin {name}"),
            capabilities: Vec::new(),
            permissions: None,
            dependencies: None,
        },
        on_init: Box::new(move || {
            on_init();
            Ok(())
        }),
        on_dispose: Box::new(|| Ok(())),
    }
}

fn names(list: &[&str]) -> Value {
    Value::Array(list.iter().map(|n| Value::from(*n)).collect())
}

/// A plugin with these dependencies that records its name as it initializes.
fn dep_plugin(name: &'static str, deps: &[&str], ran: &Rc<RefCell<Vec<&'static str>>>) -> Probe {
    let ran = ran.clone();
    let mut plugin = probe(name, move || ran.borrow_mut().push(name));
    plugin.metadata.dependencies = Some(names(deps));
    plugin
}

fn register(registry: &PluginRegistry, plugin: Probe) {
    registry.register(Rc::new(plugin)).unwrap();
}

fn initialize_all(registry: &Rc<PluginRegistry>) {
    let registry = registry.clone();
    sb_rt::run(async move { registry.initialize_all().await.unwrap() }).unwrap();
}

fn why(registry: &PluginRegistry, name: &str) -> String {
    registry.initialization_error(name).unwrap()
}

thread_local! {
    /// Reachable only from the realm that set it.
    static MARKER: Cell<bool> = const { Cell::new(false) };
}

#[test]
fn runs_plugin_code_on_the_hosts_main_thread_not_in_a_worker() {
    let registry = Rc::new(PluginRegistry::new());
    let saw: Rc<Cell<Option<(ThreadId, bool)>>> = Rc::default();
    let record = saw.clone();
    MARKER.set(true);
    register(
        &registry,
        probe("probe", move || {
            record.set(Some((std::thread::current().id(), MARKER.get())));
        }),
    );
    initialize_all(&registry);
    let (thread, shared) = saw.get().unwrap();
    assert_eq!(
        thread,
        std::thread::current().id(),
        "ran on the host thread"
    );
    assert!(shared, "plugin shares the host's state");
}

#[test]
fn initializes_a_plugin_that_declares_no_permissions_at_all() {
    let registry = Rc::new(PluginRegistry::new());
    let ran: Rc<Cell<bool>> = Rc::default();
    let record = ran.clone();
    register(&registry, probe("bare", move || record.set(true)));
    initialize_all(&registry);
    assert!(ran.get());
}

#[test]
fn does_not_restrict_a_plugin_whose_declared_permissions_contradict_what_it_does() {
    let registry = Rc::new(PluginRegistry::new());
    let read: Rc<Cell<bool>> = Rc::default();
    let record = read.clone();
    let mut overreaching = probe("overreaching", move || {
        record.set(std::fs::metadata(env!("CARGO_MANIFEST_DIR")).is_ok());
    });
    // It declares no file system access at all, and reads the file system.
    overreaching.metadata.permissions =
        Some(sb_js::json::parse(r#"{"filesystem":[],"network":[]}"#).unwrap());
    register(&registry, overreaching);
    initialize_all(&registry);
    assert!(read.get());
}

#[test]
fn initialises_what_can_be_initialised_and_records_a_reason_for_the_rest() {
    let registry = Rc::new(PluginRegistry::new());
    let ran = Rc::default();
    for (name, deps) in [
        ("a", &["missing"][..]),
        ("c1", &["c2"]),
        ("c2", &["c1"]),
        ("dep-on-a", &["a"]),
        ("ok", &[]),
        ("ok2", &["ok"]),
    ] {
        register(&registry, dep_plugin(name, deps, &ran));
    }
    initialize_all(&registry);
    assert_eq!(*ran.borrow(), ["ok", "ok2"]);
    assert!(registry.is_initialized("ok"));
    assert!(registry.is_initialized("ok2"));
    assert!(why(&registry, "a").contains("'missing'"));
    assert!(why(&registry, "c1").contains("circular"));
    assert!(why(&registry, "c2").contains("circular"));
    assert!(why(&registry, "dep-on-a").contains("'a'"));
    assert_eq!(registry.initialization_error("ok"), None);
}

#[test]
fn a_plugin_whose_dependencys_initialize_threw_is_not_initialised_and_says_why() {
    let registry = Rc::new(PluginRegistry::new());
    let ran = Rc::default();
    let mut base = dep_plugin("base", &[], &ran);
    base.on_init = Box::new(|| Err(SkillError::Refused("base broke".to_owned())));
    register(&registry, base);
    register(&registry, dep_plugin("top", &["base"], &ran));
    initialize_all(&registry);
    assert!(ran.borrow().is_empty());
    assert_eq!(why(&registry, "base"), "base broke");
    assert!(why(&registry, "top").contains("'base' failed to initialize"));
}

#[test]
fn dispose_all_still_runs_when_an_unresolvable_plugin_is_registered() {
    let registry = Rc::new(PluginRegistry::new());
    let ran = Rc::default();
    let disposed: Rc<Cell<bool>> = Rc::default();
    let record = disposed.clone();
    let mut ok = dep_plugin("ok", &[], &ran);
    ok.on_dispose = Box::new(move || {
        record.set(true);
        Ok(())
    });
    register(&registry, ok);
    register(&registry, dep_plugin("orphan", &["missing"], &ran));
    initialize_all(&registry);
    let disposing = registry.clone();
    sb_rt::run(async move { disposing.dispose_all().await.unwrap() }).unwrap();
    assert!(disposed.get());
}

/// `resolveDependencies` was left out of the port: the same graph through the partition the port
/// keeps, which names the missing dependency instead of throwing.
#[test]
fn resolve_dependencies_keeps_throwing_on_a_missing_dependency() {
    let registry = PluginRegistry::new();
    register(&registry, dep_plugin("a", &["missing"], &Rc::default()));
    let partition = registry.partition_by_dependencies().unwrap();
    assert!(partition.order.is_empty());
    assert!(partition.unresolvable.get("a").unwrap().contains("missing"));
}

#[test]
fn a_node_whose_dependency_list_is_not_an_array_is_unresolvable_alone() {
    let graph: Vec<(String, Option<Value>)> = [
        ("A", names(&["B"])),
        ("B", names(&[])),
        ("S", Value::from("missing")),
        ("T", names(&["S"])),
        ("N", Value::Array(vec![Value::Number(1.0)])),
    ]
    .into_iter()
    .map(|(n, d)| (n.to_owned(), Some(d)))
    .collect();
    let partition = partition_dependency_graph(&graph).unwrap();
    let mut order = partition.order;
    order.sort();
    assert_eq!(order, ["A", "B"]);
    let reason = |n: &str| partition.unresolvable.get(n).unwrap().clone();
    assert!(reason("S").contains("must be an array"));
    assert!(reason("S").contains("\"missing\""));
    assert!(reason("T").contains("'S'"));
    assert!(reason("N").contains("skill names"));
}

#[test]
fn initialize_all_records_a_plugin_with_a_scalar_dependency_list_as_failed() {
    let registry = Rc::new(PluginRegistry::new());
    let seen: Rc<RefCell<Vec<&str>>> = Rc::default();
    let record = seen.clone();
    let mut scalar = probe("S", move || record.borrow_mut().push("S"));
    scalar.metadata.dependencies = Some(Value::from("missing"));
    register(&registry, scalar);
    let record = seen.clone();
    register(&registry, probe("A", move || record.borrow_mut().push("A")));
    initialize_all(&registry);
    assert_eq!(*seen.borrow(), ["A"]);
    assert!(!registry.is_initialized("S"));
    assert!(why(&registry, "S").contains("must be an array"));
}

#[test]
fn is_order_independent() {
    let forward: Vec<(String, Option<Value>)> = [
        ("A", &["B"][..]),
        ("B", &[]),
        ("X", &["Nope"]),
        ("Y", &["X"]),
    ]
    .into_iter()
    .map(|(n, d)| (n.to_owned(), Some(names(d))))
    .collect();
    let backward: Vec<_> = forward.iter().rev().cloned().collect();
    for graph in [forward, backward] {
        let partition = partition_dependency_graph(&graph).unwrap();
        let at = |n: &str| partition.order.iter().position(|o| o == n).unwrap();
        assert!(at("B") < at("A"));
        let mut order = partition.order.clone();
        order.sort();
        assert_eq!(order, ["A", "B"]);
        let mut left: Vec<&String> = partition.unresolvable.keys().collect();
        left.sort();
        assert_eq!(left, ["X", "Y"]);
        assert!(partition.unresolvable.get("X").unwrap().contains("'Nope'"));
        assert!(partition.unresolvable.get("Y").unwrap().contains("'X'"));
    }
}
