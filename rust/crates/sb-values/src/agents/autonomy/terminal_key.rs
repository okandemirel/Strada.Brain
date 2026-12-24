//! `agents/autonomy/terminal-key.ts`: how a run ended, as data.

use sb_js::json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalKey {
    Done,
    TaskStuck,
    MaxStepsReached,
    TokenBudgetExceeded,
    CutShort,
    Error,
    ProviderQuota,
    ProviderAbort,
    ProviderAskUser,
    Interrupted,
}

impl TerminalKey {
    pub fn as_str(self) -> &'static str {
        match self {
            TerminalKey::Done => "done",
            TerminalKey::TaskStuck => "task_stuck",
            TerminalKey::MaxStepsReached => "max_steps_reached",
            TerminalKey::TokenBudgetExceeded => "token_budget_exceeded",
            TerminalKey::CutShort => "cut_short",
            TerminalKey::Error => "error",
            TerminalKey::ProviderQuota => "provider_quota",
            TerminalKey::ProviderAbort => "provider_abort",
            TerminalKey::ProviderAskUser => "provider_ask_user",
            TerminalKey::Interrupted => "interrupted",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        TERMINAL_KEYS.iter().copied().find(|k| k.as_str() == text)
    }
}

/// Every key. Inside one class, the key listed first is the worse one.
pub const TERMINAL_KEYS: [TerminalKey; 10] = [
    TerminalKey::TaskStuck,
    TerminalKey::MaxStepsReached,
    TerminalKey::TokenBudgetExceeded,
    TerminalKey::CutShort,
    TerminalKey::Error,
    TerminalKey::ProviderQuota,
    TerminalKey::ProviderAbort,
    TerminalKey::ProviderAskUser,
    TerminalKey::Interrupted,
    TerminalKey::Done,
];

pub const RED_TERMINALS: [TerminalKey; 5] = [
    TerminalKey::TaskStuck,
    TerminalKey::MaxStepsReached,
    TerminalKey::TokenBudgetExceeded,
    TerminalKey::CutShort,
    TerminalKey::Error,
];

pub const OUTAGE_TERMINALS: [TerminalKey; 3] = [
    TerminalKey::ProviderQuota,
    TerminalKey::ProviderAbort,
    TerminalKey::ProviderAskUser,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalClass {
    Red,
    Outage,
    Interrupted,
    Done,
}

impl TerminalClass {
    pub fn as_str(self) -> &'static str {
        match self {
            TerminalClass::Red => "red",
            TerminalClass::Outage => "outage",
            TerminalClass::Interrupted => "interrupted",
            TerminalClass::Done => "done",
        }
    }

    fn rank(self) -> u8 {
        match self {
            TerminalClass::Red => 3,
            TerminalClass::Outage => 2,
            TerminalClass::Interrupted => 1,
            TerminalClass::Done => 0,
        }
    }
}

pub fn terminal_class(key: TerminalKey) -> TerminalClass {
    if RED_TERMINALS.contains(&key) {
        TerminalClass::Red
    } else if OUTAGE_TERMINALS.contains(&key) {
        TerminalClass::Outage
    } else if key == TerminalKey::Done {
        TerminalClass::Done
    } else {
        TerminalClass::Interrupted
    }
}

/// `isTerminalKey`.
pub fn is_terminal_key(value: &Value) -> bool {
    value
        .as_str()
        .and_then(|s| s.to_utf8())
        .is_some_and(|s| TerminalKey::parse(&s).is_some())
}

/// The key that speaks for the whole run: red, then outage, then interrupted, then done.
pub fn worst_terminal(keys: impl IntoIterator<Item = TerminalKey>) -> Option<TerminalKey> {
    let order = |key: TerminalKey| TERMINAL_KEYS.iter().position(|k| *k == key);
    keys.into_iter().reduce(|worst, key| {
        let (of_key, of_worst) = (terminal_class(key).rank(), terminal_class(worst).rank());
        if of_key > of_worst || (of_key == of_worst && order(key) < order(worst)) {
            key
        } else {
            worst
        }
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunIntegritySource {
    /// `spine`: carried as data from the runtime.
    Spine,
    /// `legacy-stamp`: decoded from the system's own stamps.
    LegacyStamp,
}

impl RunIntegritySource {
    pub fn as_str(self) -> &'static str {
        match self {
            RunIntegritySource::Spine => "spine",
            RunIntegritySource::LegacyStamp => "legacy-stamp",
        }
    }
}

/// What a settled run says about its own integrity (`Task.verification.runIntegrity`).
#[derive(Clone, Debug, PartialEq)]
pub struct RunIntegrity {
    pub terminal_keys: Vec<TerminalKey>,
    pub worst: TerminalKey,
    pub source: RunIntegritySource,
    pub worker_models: Vec<String>,
    pub nodes: Option<f64>,
    pub unverified_nodes: Option<f64>,
}
