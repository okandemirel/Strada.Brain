//! `config/scope-gate-mode.ts`: the campaign scope gate's flag (`CAMPAIGN_SCOPE_GATE`).

use sb_js::JsString;
use sb_js::json::{self, Value};

/// off: today's behaviour. shadow: measured and judged, recorded only. on: the verdict decides.
pub const SCOPE_GATE_MODES: [ScopeGateMode; 3] =
    [ScopeGateMode::Off, ScopeGateMode::Shadow, ScopeGateMode::On];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScopeGateMode {
    #[default]
    Off,
    Shadow,
    On,
}

impl ScopeGateMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ScopeGateMode::Off => "off",
            ScopeGateMode::Shadow => "shadow",
            ScopeGateMode::On => "on",
        }
    }
}

pub const DEFAULT_SCOPE_GATE_MODE: ScopeGateMode = ScopeGateMode::Off;

pub const SCOPE_GATE_ENV: &str = "CAMPAIGN_SCOPE_GATE";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopeGate {
    pub mode: ScopeGateMode,
    pub warning: Option<String>,
}

/// Exactly off, shadow or on; unset or empty is the default. Anything else is off with a warning
/// that names it.
pub fn parse_scope_gate_mode(raw: Option<&str>) -> ScopeGate {
    let raw = raw.unwrap_or("");
    let value = sb_js::to_lower_case(sb_js::trim(raw));
    let found = |mode| ScopeGate {
        mode,
        warning: None,
    };
    if value.is_empty() {
        return found(DEFAULT_SCOPE_GATE_MODE);
    }
    if let Some(mode) = SCOPE_GATE_MODES.into_iter().find(|m| m.as_str() == value) {
        return found(mode);
    }
    let shown = Value::String(JsString::from(raw).slice(0, Some(40)));
    ScopeGate {
        mode: ScopeGateMode::Off,
        warning: Some(format!(
            "{SCOPE_GATE_ENV}={} is not off, shadow or on — the scope gate stays off",
            json::stringify(&shown).unwrap_or_default()
        )),
    }
}
