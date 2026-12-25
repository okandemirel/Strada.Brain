//! Which dashboard proxy paths are the owner's alone (`instance-access.ts`).

use super::model::InstanceSurface;
use crate::re::{fixed, test};

/// Paths that write this instance's setup. An exact path or a prefix; a trailing "/" means
/// prefix.
pub const SETUP_WRITE_PROXY_PATHS: [&str; 10] = [
    "/api/settings/",
    "/api/config",
    "/api/providers/switch",
    "/api/routing/preset",
    "/api/budget/config",
    "/api/models/refresh",
    // The same handler answers on both spellings.
    "/api/providers/models/refresh",
    "/api/personality/switch",
    "/api/personality/profiles",
    "/api/vaults",
];

fixed!(SKILL_INSTALL, r"^\/api\/skills\/install$", "");
fixed!(
    SKILL_TOGGLE,
    r"^\/api\/skills\/[^/]+\/(enable|disable)$",
    ""
);
fixed!(
    AGENT_CONTROL,
    r"^\/api\/agents\/[^/]+\/(stop|start|budget)$",
    ""
);

/// One of [`owner_only_proxy_routes`].
pub struct OwnerOnlyRoute {
    pub pattern: &'static sb_js::jsre::RegExp,
    pub surface: InstanceSurface,
}

/// Owner-only routes that a prefix cannot express.
pub fn owner_only_proxy_routes() -> [OwnerOnlyRoute; 3] {
    let route = |pattern, surface| OwnerOnlyRoute { pattern, surface };
    [
        route(&*SKILL_INSTALL, InstanceSurface::SetupWrite),
        route(&*SKILL_TOGGLE, InstanceSurface::SetupWrite),
        route(&*AGENT_CONTROL, InstanceSurface::InstanceControl),
    ]
}

/// Paths that control the one shared daemon.
pub const INSTANCE_CONTROL_PROXY_PATHS: [&str; 15] = [
    "/api/daemon/start",
    "/api/daemon/stop",
    "/api/user/autonomous",
    "/api/deployment/check",
    "/api/daemon/approvals/",
    "/api/update",
    "/api/mcp/reconnect",
    "/api/daemon/trigger",
    "/api/daemon/circuit/reset",
    "/api/daemon/budget/reset",
    "/api/daemon/digest/send",
    "/api/daemon/notify",
    "/api/delegations/tier",
    "/api/consolidation/run",
    "/api/consolidation/undo",
];

/// Which owner-only surface a proxy path belongs to, `None` when it is neither.
pub fn owner_only_proxy_surface(path_only: &str) -> Option<InstanceSurface> {
    if matches_any(path_only, &SETUP_WRITE_PROXY_PATHS) {
        return Some(InstanceSurface::SetupWrite);
    }
    if matches_any(path_only, &INSTANCE_CONTROL_PROXY_PATHS) {
        return Some(InstanceSurface::InstanceControl);
    }
    owner_only_proxy_routes()
        .iter()
        // Out of stack is not reachable: the expressions have no nesting to recurse on.
        .find(|route| test(route.pattern, path_only).unwrap_or(false))
        .map(|route| route.surface)
}

fn matches_any(path_only: &str, patterns: &[&str]) -> bool {
    patterns.iter().any(|pattern| {
        if pattern.ends_with('/') {
            path_only.starts_with(pattern)
        } else {
            path_only
                .strip_prefix(pattern)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        }
    })
}
