//! `ProviderHealthStatus` of `agents/providers/provider-health.ts`.

use crate::str_union::str_union;

str_union!(ProviderHealthStatus {
    Healthy = "healthy",
    Degraded = "degraded",
    Down = "down",
});
