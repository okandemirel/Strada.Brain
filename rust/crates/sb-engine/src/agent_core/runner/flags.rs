//! `agent-core/runner/flags.ts`: the legal flag sets, by id.

use sb_js::trim_units;

use crate::error::EngineError;

/// One legal combination. Every set runs the one spine on every route with the full control
/// plane; they differ in the extras.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlagSet {
    pub id: &'static str,
    pub capability_registry: bool,
    pub stream_visible_tokens: bool,
}

const fn set(id: &'static str, capability_registry: bool, stream_visible_tokens: bool) -> FlagSet {
    FlagSet {
        id,
        capability_registry,
        stream_visible_tokens,
    }
}

pub const LEGAL_FLAG_SETS: [FlagSet; 3] = [
    set("v2-all-routes+full-control-plane", false, false),
    set("v2-all+scoring+capability", true, false),
    set("v2-all+scoring+capability+streaming", true, true),
];

/// What bootstrap selects when `AGENT_CORE_FLAG_SET` is unset.
pub const PRODUCTION_DEFAULT_FLAG_SET_ID: &str = "v2-all-routes+full-control-plane";

/// Ids of deleted rollout stages: a deployment may still export one, so it resolves to the
/// production default.
const DEPRECATED_FLAG_SET_IDS: [&str; 7] = [
    "all-v1",
    "v1-driver+failure-ledger-only",
    "v1-driver+failure-ledger+run-clock",
    "v1-driver+failure-ledger+run-clock+silence-accumulator",
    "v1-driver+full-control-plane",
    "v2-worker-only+full-control-plane",
    "v2-worker+background+full-control-plane",
];

/// The set `id` names; an absent or blank id is the production default, an unknown one is
/// refused.
pub fn resolve_flag_set_by_id(id: Option<&str>) -> Result<FlagSet, EngineError> {
    let units: Vec<u16> = id.unwrap_or_default().encode_utf16().collect();
    let trimmed = String::from_utf16_lossy(trim_units(&units));
    let wanted = if trimmed.is_empty() || DEPRECATED_FLAG_SET_IDS.contains(&trimmed.as_str()) {
        PRODUCTION_DEFAULT_FLAG_SET_ID
    } else {
        &trimmed
    };
    LEGAL_FLAG_SETS
        .into_iter()
        .find(|candidate| candidate.id == wanted)
        .ok_or_else(|| EngineError::UnknownFlagSet {
            wanted: wanted.to_owned(),
            legal: LEGAL_FLAG_SETS.map(|s| s.id).join(", "),
        })
}
