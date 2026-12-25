//! The declarations of `config/subsystem-config-types.ts` this unit refers to; the rest of the
//! file belongs to a later unit.

use crate::str_union::str_union;

str_union!(ModelTier {
    Local = "local",
    Cheap = "cheap",
    Standard = "standard",
    Premium = "premium",
});
str_union!(DelegationVerbosity {
    Quiet = "quiet",
    Normal = "normal",
    Verbose = "verbose",
});

#[derive(Clone, Debug, PartialEq)]
pub struct AgentConfig {
    pub enabled: bool,
    pub default_budget_usd: f64,
    pub max_concurrent: f64,
    pub idle_timeout_ms: f64,
    pub max_memory_entries: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DelegationTypeConfig {
    pub name: String,
    pub tier: ModelTier,
    pub timeout_ms: f64,
    pub max_iterations: f64,
    pub system_prompt: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DelegationConfig {
    pub enabled: bool,
    pub max_depth: f64,
    pub max_concurrent_per_parent: f64,
    /// `Record<ModelTier, string>`, in the record's own order.
    pub tiers: Vec<(ModelTier, String)>,
    pub types: Vec<DelegationTypeConfig>,
    pub verbosity: DelegationVerbosity,
}
