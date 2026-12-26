//! What a tool call acted on, and whether a later success repairs a failure.

use std::cell::RefCell;

use sb_contracts::config::subsystem_config_types::BayesianConfig;
use sb_js::JsString;
use sb_js::json::Value;
use sb_js::jsre::{self, RegExp};

use crate::learning::scoring::confidence_scorer::ConfidenceScorer;
use crate::text::{lower, trimmed};

/// What a tool call acted on. A repair has to act on the same thing as the failure it claims to
/// repair, so the pair is compared on this and not on the tool name alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RepairTarget {
    Path(JsString),
    Command(JsString),
}

/// Input keys that name the resource a tool acted on.
const TARGET_INPUT_KEYS: [&str; 8] = [
    "path",
    "file_path",
    "filePath",
    "file",
    "filename",
    "fileName",
    "target_file",
    "notebook_path",
];

thread_local! {
    static BACKSLASHES: RefCell<Option<RegExp>> = const { RefCell::new(None) };
    static LEADING_DOT: RefCell<Option<RegExp>> = const { RefCell::new(None) };
}

/// `text.replace(pattern, replacement)` with a pattern of this crate.
pub(super) fn replace(text: &[u16], pattern: &str, flags: &str, replacement: &str) -> Vec<u16> {
    let mut re = compiled(pattern, flags);
    jsre::replace(text, &mut re, &units(replacement))
}

/// `pattern.test(text)`.
pub(super) fn test(text: &[u16], pattern: &str, flags: &str) -> bool {
    compiled(pattern, flags).test(text)
}

pub(super) fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn compiled(pattern: &str, flags: &str) -> RegExp {
    // The patterns are those of the original.
    #[allow(clippy::expect_used)]
    RegExp::new(&units(pattern), flags).expect("a pattern of the original compiles")
}

/// The named resource of a tool input, else its command line. A tool input that names neither
/// gives nothing, and nothing can never be repaired.
pub fn repair_target(input: &Value) -> Option<RepairTarget> {
    let Value::Object(record) = input else {
        return None;
    };
    let text = |key: &str| match record.get(JsString::from(key)) {
        Some(Value::String(raw)) => Some(trimmed(raw)).filter(|t| !t.is_empty()),
        _ => None,
    };
    for key in TARGET_INPUT_KEYS {
        if let Some(raw) = text(key) {
            let slashes = replace(raw.units(), r"\\", "g", "/");
            let value = replace(&slashes, r"^\.\/", "", "");
            return Some(RepairTarget::Path(JsString::from_units(value)));
        }
    }
    text("command").map(RepairTarget::Command)
}

/// Program and sub-command of the last segment of a command line: the repair's recheck is what it
/// ends with.
fn command_operation(command: &JsString) -> JsString {
    let units_of = command.units();
    // `split(/&&|\|\||;|\|/).pop()`.
    let mut last = 0;
    let mut at = 0;
    while at < units_of.len() {
        let here = units_of[at];
        let next = units_of.get(at + 1).copied();
        let width = if (here == u16::from(b'&') && next == Some(u16::from(b'&')))
            || (here == u16::from(b'|') && next == Some(u16::from(b'|')))
        {
            2
        } else if here == u16::from(b';') || here == u16::from(b'|') {
            1
        } else {
            0
        };
        if width == 0 {
            at += 1;
        } else {
            at += width;
            last = at;
        }
    }
    let segment = sb_js::trim_units(&units_of[last..]);
    let mut assignment = compiled(r"^\w+=", "");
    let mut operation: Vec<u16> = Vec::new();
    let mut taken = 0;
    for token in segment.split(|u| crate::text::is_space(*u)) {
        if token.is_empty() || assignment.test(token) {
            continue;
        }
        if taken == 2 {
            break;
        }
        if taken == 1 {
            operation.push(u16::from(b' '));
        }
        operation.extend_from_slice(token);
        taken += 1;
    }
    lower(&JsString::from_units(operation))
}

/// Whether `success` repairs `failure`: the same named resource, or a command that re-runs the
/// failed operation.
pub fn is_repair_of(failure: Option<&RepairTarget>, success: Option<&RepairTarget>) -> bool {
    match (failure, success) {
        (Some(RepairTarget::Path(failed)), Some(RepairTarget::Path(done))) => failed == done,
        (Some(RepairTarget::Command(failed)), Some(RepairTarget::Command(done))) => {
            let operation = command_operation(failed);
            !operation.is_empty() && operation == command_operation(done)
        }
        _ => false,
    }
}

const UNVERIFIED_REPAIR_ACTIONS: [&str; 2] = [
    // Any later success on the same tool was once booked as the repair, and its command or file
    // body became the action.
    r"^When \S+ fails with this pattern, the resolution involved: ",
    // A repair with no target: it names nothing a run would not try anyway.
    r"^When \S+ fails with this pattern, the resolution was to retry with corrected input$",
];

/// Whether an auto-resolved error_fix action carries no repair the pipeline saw act on the
/// failure's target.
pub fn is_unverified_repair_action(action: &JsString) -> bool {
    let text = trimmed(action);
    UNVERIFIED_REPAIR_ACTIONS
        .iter()
        .any(|pattern| test(text.units(), pattern, ""))
}

/// The confidence bar for promotion to permanent and for runtime artifacts: the configured
/// threshold, or, when that is out of reach, the confidence a flawless record of
/// `promotion_min_observations` clean runs reaches.
pub fn reachable_auto_evolve_bar(config: &BayesianConfig, scorer: &ConfidenceScorer) -> f64 {
    let runs = config.promotion_min_observations;
    // `Math.max(1, n)`: a NaN stays.
    let runs = if runs.is_nan() { runs } else { runs.max(1.0) };
    let flawless = scorer.confidence_after_clean_runs(runs, config.verdict_clean_success);
    // A hair under, so the record that defines the bar also clears it.
    let bar = flawless - 1e-9;
    if bar.is_nan() || config.auto_evolve_threshold.is_nan() {
        f64::NAN
    } else {
        config.auto_evolve_threshold.min(bar)
    }
}
