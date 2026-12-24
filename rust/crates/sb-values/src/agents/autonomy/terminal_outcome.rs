//! `agents/autonomy/terminal-outcome.ts`: which terminal outcomes mean the run did not succeed.

use sb_js::JsString;

use super::terminal_key::{TERMINAL_KEYS, TerminalKey};
use crate::agents::resilience_messages::{MessageKey, renderings_of};
use crate::js_regex::{replace, split, test};

/// The set, in insertion order.
pub const FAILED_TERMINAL_KEYS: [&str; 5] = [
    "provider_abort",
    "provider_quota",
    "task_stuck",
    "token_budget_exceeded",
    "cost_budget_exceeded",
];

pub fn is_failed_terminal_key(key: Option<&str>) -> bool {
    key.is_some_and(|key| FAILED_TERMINAL_KEYS.contains(&key))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunStatus {
    Completed,
    Failed,
    Blocked,
}

/// Whether the provider registry says a quota stopped the run; asked only when the reason does
/// not already say why.
pub type QuotaStopped<'a> = Option<&'a mut dyn FnMut() -> bool>;

#[derive(Clone, Copy)]
struct Reading {
    key: TerminalKey,
    message: Option<MessageKey>,
}

fn said(key: TerminalKey, message: MessageKey) -> Option<Reading> {
    Some(Reading {
        key,
        message: Some(message),
    })
}

fn silent(key: TerminalKey) -> Option<Reading> {
    Some(Reading { key, message: None })
}

/// Every reason but `parent-cancelled`, which wraps another.
fn read_plain_reason(reason: &str) -> Option<Reading> {
    use MessageKey as M;
    use TerminalKey as K;
    if reason.starts_with("budget-exhausted") {
        return if reason.ends_with(":tokens") {
            said(K::TokenBudgetExceeded, M::TokenBudgetExceeded)
        } else {
            said(K::CutShort, M::CostBudgetExceeded)
        };
    }
    if reason.starts_with("provider-stall") {
        return said(K::ProviderAbort, M::ProviderAbort);
    }
    if reason.starts_with("hard-timeout") || reason == "task-inactivity" {
        return said(K::CutShort, M::ProviderAbort);
    }
    if reason.starts_with("verdict-stop") {
        return if reason.ends_with(":loop-detected") {
            said(K::TaskStuck, M::TaskStuck)
        } else {
            said(K::ProviderAbort, M::ProviderAbort)
        };
    }
    if reason.contains("ask_user") || reason.contains("provider_unavailable") {
        return said(K::ProviderAskUser, M::ProviderAskUser);
    }
    match reason {
        "provider-failure" => said(K::ProviderAbort, M::TaskStuck),
        "max-tokens-runaway" | "epoch-budget-exhausted" => said(K::TaskStuck, M::TaskStuck),
        "max-iterations" => said(K::MaxStepsReached, M::MaxStepsReached),
        "user-cancel" | "task-winddown" => silent(K::Interrupted),
        "first-success-satisfied" => silent(K::Done),
        "failed"
        | "terminal-failure"
        | "blocked"
        | "blocked:question"
        | "self-managed-write-rejected" => silent(K::TaskStuck),
        "done" | "end_turn" | "plan-review" | "goal-handoff" => silent(K::Done),
        _ => None,
    }
}

/// What `/^parent-cancelled\((.*)\)$/s` captures.
fn wrapped_reason(reason: &str) -> Option<&str> {
    reason.strip_prefix("parent-cancelled(")?.strip_suffix(')')
}

fn read_reason(reason: &str) -> Option<Reading> {
    if let Some(read) = read_plain_reason(reason) {
        return Some(read);
    }
    if !reason.starts_with("parent-cancelled") {
        return None;
    }
    // The original recurses to the root cause; the key of the root is what comes back up.
    let mut inner = wrapped_reason(reason);
    let key = loop {
        let Some(root) = inner else {
            break TerminalKey::Interrupted;
        };
        if let Some(read) = read_plain_reason(root) {
            break read.key;
        }
        if !root.starts_with("parent-cancelled") {
            break TerminalKey::Interrupted;
        }
        inner = wrapped_reason(root);
    };
    said(key, MessageKey::ProviderAbort)
}

fn read_terminal(
    reason: Option<&str>,
    status: Option<RunStatus>,
    quota_stopped: QuotaStopped<'_>,
) -> Reading {
    let read = reason.filter(|r| !r.is_empty()).and_then(read_reason);
    if let Some(read) = read.filter(|r| r.message.is_some()) {
        return read;
    }
    if status == Some(RunStatus::Failed) {
        let quota = quota_stopped.is_some_and(|ask| ask());
        return Reading {
            key: read.map_or(
                if quota {
                    TerminalKey::ProviderQuota
                } else {
                    TerminalKey::Error
                },
                |r| r.key,
            ),
            message: Some(if quota {
                MessageKey::ProviderQuota
            } else {
                MessageKey::ProviderAbort
            }),
        };
    }
    Reading {
        key: read.map_or(
            if status == Some(RunStatus::Blocked) {
                TerminalKey::Error
            } else {
                TerminalKey::Done
            },
            |r| r.key,
        ),
        message: None,
    }
}

/// `terminalKeyOf`: how the run ended, as data.
pub fn terminal_key_of(
    reason: Option<&str>,
    status: Option<RunStatus>,
    quota_stopped: QuotaStopped<'_>,
) -> TerminalKey {
    read_terminal(reason, status, quota_stopped).key
}

/// `terminalMessageKeyOf`: the notice for a terminal the run left no visible message for.
pub fn terminal_message_key_of(
    reason: Option<&str>,
    status: Option<RunStatus>,
    quota_stopped: QuotaStopped<'_>,
) -> Option<MessageKey> {
    read_terminal(reason, status, quota_stopped).message
}

/// The notices the system writes into a run's result when the run stops.
const STAMPED_KEYS: [(TerminalKey, MessageKey); 5] = [
    (TerminalKey::TaskStuck, MessageKey::TaskStuck),
    (TerminalKey::ProviderAbort, MessageKey::ProviderAbort),
    (TerminalKey::ProviderQuota, MessageKey::ProviderQuota),
    (
        TerminalKey::TokenBudgetExceeded,
        MessageKey::TokenBudgetExceeded,
    ),
    (TerminalKey::MaxStepsReached, MessageKey::MaxStepsReached),
];

js_regex!(CJK_RE, "[぀-ヿ㐀-鿿가-힯]", "");
js_regex!(SPACE_RUN_RE, r"\s+", "g");
js_regex!(PARAM_RE, r"\{[a-z]+\}", "");
js_regex!(SENTENCE_END_RE, r"(?<=[.!?])\s+|(?<=[。！？])", "");

fn collapse_space(text: &[u16]) -> Vec<u16> {
    sb_js::trim_units(&replace(&SPACE_RUN_RE, text, " ")).to_vec()
}

/// The fixed text of a template that only the template holds.
fn stamp_pieces(template: &str) -> Vec<Vec<u16>> {
    let units: Vec<u16> = template.encode_utf16().collect();
    let mut pieces: Vec<Vec<u16>> = Vec::new();
    for segment in split(&PARAM_RE, &units) {
        let mut candidates = vec![segment.clone()];
        candidates.extend(split(&SENTENCE_END_RE, &segment));
        for piece in candidates {
            let text = collapse_space(&piece);
            let least = if test(&CJK_RE, &text) { 15 } else { 40 };
            if text.len() >= least && !pieces.contains(&text) {
                pieces.push(text);
            }
        }
    }
    pieces
}

type Pieces = Vec<(TerminalKey, Vec<Vec<u16>>)>;

thread_local! {
    static STAMP_PIECES: Pieces = STAMPED_KEYS
        .iter()
        .map(|&(key, message)| {
            let pieces = renderings_of(message).into_iter().flat_map(stamp_pieces).collect();
            (key, pieces)
        })
        .collect();
}

/// Whether a text is nothing but one of those notices, as the system renders it.
pub fn is_stock_notice(text: Option<&JsString>) -> bool {
    let flat = collapse_space(text.map_or(&[], JsString::units));
    STAMPED_KEYS.iter().any(|&(_, message)| {
        renderings_of(message).into_iter().any(|notice| {
            let units: Vec<u16> = notice.encode_utf16().collect();
            collapse_space(&units) == flat
        })
    })
}

/// The system's own terminal notices in a stored result, in any locale, worst first.
pub fn system_stamps_in(text: Option<&JsString>) -> Vec<TerminalKey> {
    let Some(text) = text.filter(|t| !t.is_empty()) else {
        return Vec::new();
    };
    let haystack = collapse_space(text.units());
    STAMP_PIECES.with(|all| {
        TERMINAL_KEYS
            .iter()
            .copied()
            .filter(|key| {
                all.iter()
                    .find(|(of, _)| of == key)
                    .is_some_and(|(_, pieces)| pieces.iter().any(|p| contains(&haystack, p)))
            })
            .collect()
    })
}

fn contains(haystack: &[u16], needle: &[u16]) -> bool {
    needle.is_empty() || haystack.windows(needle.len()).any(|w| w == needle)
}
