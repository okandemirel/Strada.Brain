//! What a batch of Strada.MCP runs through the registry, beyond what a recording of the original
//! can show: the caller's `AsyncLocalStorage`, a helper that was lost, and what is left behind.

#![allow(clippy::unwrap_used)]

mod common;

use std::rc::Rc;

use common::Rig;
use common::strada_mcp::install;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{Object, parse};
use sb_toolset::core::tool_registry::{ToolRegistry, ToolRegistryOptions};

/// What a caller keeps in an `AsyncLocalStorage`.
struct Owner(&'static str);

/// Says whose call it runs in.
struct WhoAmI;

#[async_trait::async_trait(?Send)]
impl IToolBase for WhoAmI {
    fn name(&self) -> String {
        "who_am_i".to_owned()
    }

    fn description(&self) -> String {
        "mine".to_owned()
    }

    fn input_schema(&self) -> Object {
        Object::new()
    }

    async fn execute(&self, _: Object, _: ToolContext) -> Result<ToolExecutionResult, AppError> {
        let before = sb_rt::ambient_of::<Owner>().map_or("nobody", |owner| owner.0);
        sb_rt::sleep(1.0).await;
        let after = sb_rt::ambient_of::<Owner>().map_or("nobody", |owner| owner.0);
        Ok(ToolExecutionResult {
            content: format!("{before}, {after}").as_str().into(),
            ..ToolExecutionResult::default()
        })
    }
}

impl ITool for WhoAmI {}

/// `registry` with a batch tool of Strada.MCP and [`WhoAmI`].
async fn batching(world: &Rig, registry: ToolRegistry) -> ToolRegistry {
    let package = world.temp.at("mcp");
    let scenario = r#"{"without":["dist/bridge/unity-editor-router.js"],"tools":[
        {"name":"batch_execute","batch":true,"metadata":{"category":"unity","readOnly":true}}]}"#;
    install(&package, &parse(scenario).unwrap(), "");
    let mut config = world.config();
    config.strada.mcp_path = Some(package);
    config.strada.unity_bridge_auto_connect = false;
    let options = ToolRegistryOptions::default();
    registry.initialize(&config, options).await.unwrap();
    assert_eq!(registry.get_strada_mcp_load_failure(), None);
    registry.wait_for_registrations().await.unwrap();
    registry.register(Rc::new(WhoAmI), None).unwrap();
    registry
}

async fn ask(registry: &ToolRegistry) -> String {
    let input = parse(r#"{"operations":[{"tool":"who_am_i"}]}"#).unwrap();
    let input = input.as_object().unwrap().clone();
    let context = ToolContext::default();
    let result = registry.execute("batch_execute", input, context).await;
    result.unwrap().content.to_string_lossy()
}

#[test]
fn an_operation_runs_in_the_async_local_storage_of_the_batch() {
    let world = Rig::new("batch-ambient");
    sb_rt::run(async move {
        let registry = batching(&world, world.registry()).await;
        let asked = |name| sb_rt::with_ambient(Owner(name), ask(&registry));
        assert_eq!(asked("ada").await, r#"[["who_am_i","ada, ada",null,null]]"#);
        assert_eq!(asked("bo").await, r#"[["who_am_i","bo, bo",null,null]]"#);
        assert_eq!(
            ask(&registry).await,
            r#"[["who_am_i","nobody, nobody",null,null]]"#
        );
    })
    .unwrap();
}

/// `core/strada-mcp-lease-bridge.test.ts`: what holds for a bridge tool in a leased run, with the
/// Editor on the real project, holds for an operation inside a batch.
#[test]
fn holds_the_same_for_an_operation_inside_a_batch_as_the_hosts_registry_loads_the_tools() {
    let world = Rig::new("batch-lease");
    let (real, lease) = (world.temp.dir("project"), world.temp.dir("lease"));
    let scenario = r#"{"world":{"status":{"connected":true,"connectionState":"connected",
            "activeInstance":{"instanceId":"i1","projectPath":"<root>/project"}}},"tools":[
        {"name":"unity_create_scene","metadata":{"category":"unity","requiresBridge":true,"readOnly":false}},
        {"name":"unity_compile_wait","metadata":{"category":"unity","requiresBridge":true,"readOnly":true}},
        {"name":"file_write","metadata":{"category":"unity","readOnly":false}},
        {"name":"batch_execute","batch":true,"metadata":{"category":"unity","readOnly":false}}]}"#;
    let package = world.temp.at("mcp");
    install(
        &package,
        &parse(scenario).unwrap(),
        world.temp.path().to_str().unwrap(),
    );
    let mut config = world.config();
    config.strada.mcp_path = Some(package.clone());
    config.strada.unity_bridge_auto_connect = true;
    sb_rt::run(async move {
        let registry = world.registry();
        let options = ToolRegistryOptions::default();
        registry.initialize(&config, options).await.unwrap();
        for _ in 0..100 {
            if registry.get_strada_mcp_runtime_status().unwrap().unwrap().bridge_connected {
                break;
            }
            sb_rt::sleep(10.0).await;
        }
        let input = parse(
            r#"{"operations":[{"tool":"unity_create_scene"},{"tool":"unity_compile_wait"},{"tool":"file_write"}]}"#,
        )
        .unwrap();
        let context = ToolContext {
            project_path: lease.clone(),
            source_project_path: Some(real),
            working_directory: lease,
            ..ToolContext::default()
        };
        let input = input.as_object().unwrap().clone();
        let result = registry.execute("batch_execute", input, context).await.unwrap();

        let results = parse(&result.content.to_string_lossy()).unwrap();
        let said = |at: usize| {
            let result = &results.as_array().unwrap()[at].as_array().unwrap()[1];
            result.as_str().unwrap().to_string_lossy()
        };
        let trace = std::fs::read_to_string(format!("{package}/trace")).unwrap();
        let ran = |name: &str| trace.contains(&format!(r#"["execute","{name}""#));
        assert!(said(0).contains("would act outside this run's work"), "{}", said(0));
        assert!(!ran("unity_create_scene"));
        assert!(said(1).contains("this run's own edits are not in it"), "{}", said(1));
        assert!(ran("unity_compile_wait"));
        // A name the host has its own tool for runs that one, not Strada.MCP's.
        assert!(!said(2).contains("not found"));
        assert!(!ran("file_write"));
    })
    .unwrap();
}

/// `SIGKILL`, by the number Node has for it on every system.
const SIGKILL: i32 = 9;

/// A signal to a process this test started; signal 0 only asks.
#[cfg(unix)]
fn kill(pid: u32, signal: i32) -> bool {
    // SAFETY: a signal to a process this test started; signal 0 only asks.
    #[allow(unsafe_code)]
    unsafe {
        libc::kill(libc::pid_t::try_from(pid).unwrap(), signal) == 0
    }
}

/// `process.kill` of Windows.
#[cfg(windows)]
fn kill(pid: u32, signal: i32) -> bool {
    sb_log::node_process::kill(i32::try_from(pid).unwrap(), signal).is_ok()
}

#[test]
fn a_helper_started_anew_still_resolves_with_the_registry() {
    let world = Rig::new("batch-restart");
    sb_rt::run(async move {
        let registry = batching(&world, world.registry()).await;
        let first = world.helper.pid().unwrap();
        assert!(kill(first, SIGKILL));
        let mut answer = String::new();
        for _ in 0..200 {
            sb_rt::sleep(50.0).await;
            answer = ask(&registry).await;
            if answer.starts_with("[[") {
                break;
            }
        }
        assert_eq!(answer, r#"[["who_am_i","nobody, nobody",null,null]]"#);
        assert_ne!(world.helper.pid(), Some(first));
        // A change made after it is heard of too.
        assert!(registry.unregister("who_am_i"));
        assert_eq!(ask(&registry).await, r#"[["who_am_i","not found"]]"#);
    })
    .unwrap();
}

#[test]
fn a_registry_that_is_dropped_leaves_no_helper_behind() {
    let world = Rig::new("batch-drop");
    let own = common::helper();
    let host = common::host(&world.temp, &own, common::Choice::default());
    sb_rt::run(async move {
        let registry = batching(&world, ToolRegistry::new(&[], host)).await;
        assert!(ask(&registry).await.contains("nobody"));
        let pid = own.pid().unwrap();
        drop((registry, own));
        for _ in 0..100 {
            if !kill(pid, 0) {
                return;
            }
            sb_rt::sleep(20.0).await;
        }
        panic!("the helper outlived the registry");
    })
    .unwrap();
}
