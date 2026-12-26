//! `agent-core/routing/routing-presets.ts`.

use sb_contracts::agent_core::routing::routing_types::{RoutingPreset, RoutingWeights};

/// `ROUTING_PRESETS[preset]`.
pub const fn routing_preset(preset: RoutingPreset) -> RoutingWeights {
    let (cost_weight, capability_weight, speed_weight, diversity_weight) = match preset {
        RoutingPreset::Budget => (0.6, 0.2, 0.2, 0.0),
        RoutingPreset::Balanced => (0.2, 0.4, 0.1, 0.3),
        RoutingPreset::Performance => (0.0, 0.6, 0.2, 0.2),
    };
    RoutingWeights {
        cost_weight,
        capability_weight,
        speed_weight,
        diversity_weight,
    }
}
