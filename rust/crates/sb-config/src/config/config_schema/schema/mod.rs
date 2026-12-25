//! The fields of `configSchema`, a file for each domain. The order of the fields is the order of
//! the issues, so the domains are chained as the original declares them.

mod agents;
mod auto_update;
mod channels;
mod control;
mod daemon;
mod dashboard;
mod deployment;
mod features;
mod identity;
mod integrations;
mod learning;
mod limits;
mod memory;
mod model;
mod project;
mod providers;
mod rag;
mod reretrieval;
mod runtime;
mod security;
mod supervisor;

use sb_js::zod::Schema;

/// The fields of `configSchema`, in its order.
pub(super) fn fields() -> Vec<(&'static str, Schema)> {
    [
        providers::fields(),
        channels::fields(),
        security::fields(),
        project::fields(),
        dashboard::fields(),
        model::fields(),
        memory::fields(),
        rag::fields(),
        features::fields(),
        limits::fields(),
        integrations::fields(),
        runtime::fields(),
        learning::fields(),
        identity::fields(),
        daemon::fields(),
        reretrieval::fields(),
        agents::fields(),
        deployment::fields(),
        control::fields(),
        auto_update::fields(),
        supervisor::fields(),
    ]
    .into_iter()
    .flatten()
    .collect()
}
