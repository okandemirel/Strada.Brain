//! `dashboard/workspace-bus.ts`. A new one is `typed_event_bus::<WorkspaceEvent>()`.

use crate::dashboard::workspace_events::WorkspaceEvent;

pub type WorkspaceBus = sb_rt::Bus<WorkspaceEvent>;
