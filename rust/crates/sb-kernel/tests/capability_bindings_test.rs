//! `agent-core/control/capability-bindings.test.ts`.

use std::rc::Rc;

use sb_kernel::agent_core::control::*;

fn meta(requires_bridge: Option<bool>, category: Option<&str>) -> &'static str {
    capability_for_tool(Some(&ToolCapabilityMeta {
        requires_bridge,
        category,
    }))
}

fn mk() -> CapabilityRegistry {
    CapabilityRegistry::new(Rc::new(FakeClock::new(0.0)), DEFAULT_CAPABILITY_CONFIG)
}

fn seed(reg: &CapabilityRegistry, mcp_connected: Option<bool>) {
    seed_capabilities(reg, CapabilitySeedSignals { mcp_connected });
}

#[test]
fn requires_bridge_binds_to_mcp_strada_regardless_of_category() {
    assert_eq!(meta(Some(true), None), CAPABILITY_MCP_STRADA);
    assert_eq!(meta(Some(true), Some("FILE")), CAPABILITY_MCP_STRADA);
}

#[test]
fn dotnet_binds_to_dotnet_cli_and_browser_to_network_case_insensitively() {
    assert_eq!(meta(None, Some("DOTNET")), CAPABILITY_DOTNET);
    assert_eq!(meta(None, Some("dotnet")), CAPABILITY_DOTNET);
    assert_eq!(meta(None, Some("BROWSER")), CAPABILITY_NETWORK);
}

#[test]
fn everything_else_binds_to_in_process() {
    assert_eq!(meta(None, Some("FILE")), CAPABILITY_IN_PROCESS);
    assert_eq!(meta(None, Some("SEARCH")), CAPABILITY_IN_PROCESS);
    assert_eq!(meta(None, Some("GIT")), CAPABILITY_IN_PROCESS);
    assert_eq!(meta(None, None), CAPABILITY_IN_PROCESS);
    assert_eq!(capability_for_tool(None), CAPABILITY_IN_PROCESS);
}

#[test]
fn in_process_and_network_always_seed_live() {
    let reg = mk();
    seed(&reg, None);
    assert!(reg.is_live(CAPABILITY_IN_PROCESS));
    assert!(reg.is_live(CAPABILITY_NETWORK));
    let a = reg.advertisement(CAPABILITY_NETWORK);
    assert_eq!((a.advertise, a.warn), (true, false));
}

#[test]
fn mcp_strada_seeds_live_when_the_bridge_is_connected_unknown_when_not() {
    let connected = mk();
    seed(&connected, Some(true));
    assert!(connected.is_live(CAPABILITY_MCP_STRADA));

    let offline = mk();
    seed(&offline, Some(false));
    assert_eq!(
        offline.effective_status(CAPABILITY_MCP_STRADA),
        CapabilityStatus::Unknown
    );
    let a = offline.advertisement(CAPABILITY_MCP_STRADA);
    assert_eq!((a.advertise, a.warn), (false, false));
}

#[test]
fn mcp_strada_is_never_seeded_down() {
    let reg = mk();
    seed(&reg, Some(false));
    let state = reg.get_state(CAPABILITY_MCP_STRADA);
    assert_eq!(state.map(|s| s.status), Some(CapabilityStatus::Unknown));
    assert!(reg.can_attempt(CAPABILITY_MCP_STRADA));
}

#[test]
fn dotnet_cli_seeds_live_optimistically() {
    let reg = mk();
    seed(&reg, None);
    assert!(reg.is_live(CAPABILITY_DOTNET));
}
