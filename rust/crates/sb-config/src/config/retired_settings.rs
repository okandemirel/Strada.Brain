//! `config/retired-settings.ts`: settings a release stopped reading, which a boot still names.

use sb_log::runtime_paths::Env;

const GOAL_EXECUTOR_GONE: &str = "the goal executor that read it was folded into the supervisor. Tune SUPERVISOR_MAX_PARALLEL_NODES and SUPERVISOR_MAX_FAILURE_BUDGET instead.";

const RETIRED_SETTINGS: [(&str, &str); 7] = [
    ("GOAL_MAX_RETRIES", GOAL_EXECUTOR_GONE),
    ("GOAL_MAX_FAILURES", GOAL_EXECUTOR_GONE),
    ("GOAL_PARALLEL_EXECUTION", GOAL_EXECUTOR_GONE),
    ("GOAL_MAX_PARALLEL", GOAL_EXECUTOR_GONE),
    ("STRADA_GOAL_ESCALATION_TIMEOUT_MINUTES", GOAL_EXECUTOR_GONE),
    ("STRADA_GOAL_MAX_REDECOMPOSITIONS", GOAL_EXECUTOR_GONE),
    (
        "STRADA_VAULT_EMBEDDING_FALLBACK",
        "the vault always builds; without an embedding provider it indexes with a hash embedder, and its vector store is non-semantic, so retrieval is lexical either way.",
    ),
];

/// The retired settings `env` sets to a non-empty value, in declaration order.
pub fn find_retired_settings(env: &Env) -> Vec<String> {
    RETIRED_SETTINGS
        .iter()
        .filter(|(name, _)| !env.get(*name).map_or("", |v| sb_js::trim(v)).is_empty())
        .map(|(name, _)| (*name).to_owned())
        .collect()
}

/// The startup notice for one retired setting.
pub fn describe_retired_setting(name: &str) -> String {
    let reason = RETIRED_SETTINGS
        .iter()
        .find(|(known, _)| *known == name)
        .map_or("nothing reads it.", |(_, reason)| reason);
    format!("{name} is set but no longer read: {reason} Remove it from .env.")
}
