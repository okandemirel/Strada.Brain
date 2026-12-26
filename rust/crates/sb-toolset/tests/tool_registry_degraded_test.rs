//! `core/tool-registry-degraded.test.ts`: what a session says when it comes up without its
//! Unity tools.

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::Rig;
use sb_config::config::config_types::Config;
use sb_nodehost::core::strada_mcp_tool_loader::{LoadError, McpThrown};
use sb_toolset::core::tool_registry::{ToolRegistry, ToolRegistryOptions};

/// A configuration that points the loader at a path that cannot load.
fn broken(world: &Rig) -> Config {
    let mut config = world.config();
    config.unity_project_path = "/nonexistent/project/that/cannot/resolve".to_owned();
    config.strada.mcp_path =
        Some("/nonexistent/project/that/cannot/resolve/Packages/Submodules/Strada.MCP".to_owned());
    config
}

fn options(notices: &Rc<RefCell<Vec<String>>>) -> ToolRegistryOptions {
    let notices = notices.clone();
    ToolRegistryOptions {
        on_degraded: Some(Rc::new(move |notice| {
            notices.borrow_mut().push(notice.to_string_lossy());
            Ok(())
        })),
        ..ToolRegistryOptions::default()
    }
}

fn initialize(registry: &ToolRegistry, config: &Config, options: ToolRegistryOptions) {
    let (registry, config) = (registry.clone(), config.clone());
    sb_rt::run(async move { registry.initialize(&config, options).await.unwrap() }).unwrap();
}

#[test]
fn does_not_throw_a_broken_submodule_must_not_take_the_session_down() {
    let world = Rig::new("degraded-throw");
    initialize(&world.registry(), &broken(&world), options(&Rc::default()));
}

#[test]
fn still_registers_the_built_in_tools_it_does_have() {
    let world = Rig::new("degraded-builtin");
    let registry = world.registry();
    initialize(&registry, &broken(&world), options(&Rc::default()));
    assert!(!registry.get_all_tools().is_empty());
}

#[test]
fn survives_a_caller_that_never_passed_a_notice_sink() {
    let world = Rig::new("degraded-silent");
    initialize(
        &world.registry(),
        &broken(&world),
        ToolRegistryOptions::default(),
    );
}

/// A registry whose loader rejects with what `error` builds.
fn degraded(world: &Rig, error: fn() -> LoadError) -> (ToolRegistry, Vec<String>) {
    let mut host = world.host();
    host.strada_mcp = Rc::new(move |_| Box::pin(async move { Err(error()) }));
    let registry = ToolRegistry::new(&[], host);
    let notices = Rc::default();
    initialize(&registry, &broken(world), options(&notices));
    let notices = notices.borrow().clone();
    (registry, notices)
}

fn missing_package() -> LoadError {
    LoadError::Thrown(McpThrown::new("Cannot find package 'zod'"))
}

fn refusal() -> LoadError {
    LoadError::Untrusted(
        "Strada.MCP at /p/Packages/Submodules/Strada.MCP is inside the Unity project. Set \
         STRADA_MCP_ALLOW_PROJECT_LOCAL=true to trust this copy."
            .to_owned(),
    )
}

#[test]
fn names_the_capabilities_that_are_gone_not_just_the_error() {
    let world = Rig::new("degraded-names");
    let (_, notices) = degraded(&world, missing_package);
    assert!(notices[0].contains("Unity toolchain unavailable"));
    assert!(notices[0].contains("play-mode verification"));
    assert!(notices[0].contains("Asset Store"));
}

#[test]
fn carries_the_underlying_cause_through_so_it_can_be_acted_on() {
    let world = Rig::new("degraded-cause");
    let (_, notices) = degraded(&world, missing_package);
    assert!(notices[0].contains("Cannot find package 'zod'"));
}

#[test]
fn says_what_to_actually_do_about_it() {
    let world = Rig::new("degraded-advice");
    let (_, notices) = degraded(&world, missing_package);
    assert!(notices[0].contains("npm install"));
    assert!(notices[0].contains("Packages/Submodules/Strada.MCP"));
}

#[test]
fn offers_the_opt_in_not_npm_install_when_the_location_was_refused() {
    let world = Rig::new("degraded-refused");
    let (registry, notices) = degraded(&world, refusal);
    assert!(notices[0].contains("was not loaded"));
    assert!(notices[0].contains("STRADA_MCP_ALLOW_PROJECT_LOCAL=true"));
    assert!(!notices[0].contains("npm install"));
    let failure = registry.get_strada_mcp_load_failure().unwrap();
    assert!(failure.refused);
    assert!(
        failure
            .detail
            .to_string_lossy()
            .contains("STRADA_MCP_ALLOW_PROJECT_LOCAL=true")
    );
}

#[test]
fn keeps_a_load_that_threw_as_not_refused_for_the_boot_report() {
    let world = Rig::new("degraded-kept");
    let (registry, _) = degraded(&world, missing_package);
    let failure = registry.get_strada_mcp_load_failure().unwrap();
    assert!(!failure.refused);
    assert_eq!(
        failure.detail.to_string_lossy(),
        "Cannot find package 'zod'"
    );
}
