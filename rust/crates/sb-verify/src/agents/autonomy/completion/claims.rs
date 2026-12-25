//! What a draft claims: that a check ran, that the task is done, and what it leaves open.

use sb_contracts::agents::agent_state::StepResult;
use sb_js::{JsError, JsString, len16};

use crate::agents::autonomy::constants::runs_verification_check;
use crate::agents::autonomy::review_text::{join, lower, trim, words};
use crate::agents::autonomy::self_verification::{
    OutputVerdict, ShellRun, shell_verification, verifier_output_verdict,
};

/// Whether a step ran a check. A `shell_exec` step is one when the command it ran invokes a
/// verifier, never by the words of its output; a step with no recorded command is not one.
pub fn is_verification_step(tool_name: &str, command: Option<&JsString>) -> Result<bool, JsError> {
    if tool_name == "shell_exec" {
        return Ok(match command {
            Some(command) => shell_verification(&command.to_string_lossy())? != ShellRun::No,
            None => false,
        });
    }
    Ok(runs_verification_check(tool_name))
}

/// What a verification step measured, or `None` for a step that is not one.
pub fn verification_step_verdict(step: &StepResult) -> Result<Option<OutputVerdict>, JsError> {
    if !is_verification_step(&step.tool_name, step.command.as_ref())? {
        return Ok(None);
    }
    verifier_output_verdict(
        &step.tool_name,
        !step.success,
        &step.summary.to_string_lossy(),
    )
    .map(Some)
}

/// Deliverables the task enumerated that a completion claim never mentions.
pub fn completion_omits_named_deliverables(
    prompt: Option<&JsString>,
    draft: Option<&JsString>,
) -> Result<Vec<JsString>, JsError> {
    let draft = draft.map(trim).unwrap_or_default();
    if draft.is_empty() || !draft_claims_completion(&draft)? {
        return Ok(Vec::new());
    }
    let labels = match prompt {
        Some(prompt) => enumerated_deliverable_labels(prompt)?,
        None => Vec::new(),
    };
    if labels.len() < 2 {
        return Ok(Vec::new());
    }
    let haystack = collapse_for_mention(&draft.to_string_lossy())?;
    let mut omitted = Vec::new();
    for label in labels {
        if let Some(term) = distinctive_term(&label.to_string_lossy())?
            && !haystack.contains(&term)
        {
            omitted.push(label);
        }
    }
    Ok(omitted)
}

/// Bullet or numbered lines that read as a deliverable, in the order the task listed them.
fn enumerated_deliverable_labels(prompt: &JsString) -> Result<Vec<JsString>, JsError> {
    let item = re!(r"^\s*(?:[-*\u2022]|\d+[.)])\s+(.+)$", "u");
    let mut labels = Vec::new();
    for raw in prompt.units().split(|&u| u == u16::from(b'\n')) {
        let line = trim(&JsString::from_units(raw.to_vec()));
        let Some(body) = item.group(&line.to_string_lossy())? else {
            continue;
        };
        // The group runs to the end of the line.
        let from = line.len().saturating_sub(sb_js::len16(&body));
        let body = JsString::from_units(line.units().get(from..).unwrap_or_default().to_vec());
        let head = match body.units().iter().position(|&u| u == u16::from(b':')) {
            Some(colon) => {
                JsString::from_units(body.units().get(..colon).unwrap_or_default().to_vec())
            }
            None => opening_words(&body)?,
        };
        let label = trim(&head);
        if !label.is_empty() {
            labels.push(label);
        }
    }
    Ok(labels)
}

/// The opening words of a deliverable written without a colon, ending on a word that can end a
/// phrase.
fn opening_words(body: &JsString) -> Result<JsString, JsError> {
    let mut words = words(body);
    words.truncate(4);
    while words.len() > 1 {
        let last = words
            .last()
            .map(JsString::to_string_lossy)
            .unwrap_or_default();
        let bare = re!(r"[^a-z0-9]", "gu").replace(&sb_js::to_lower_case(&last), "")?;
        if !LABEL_TAIL_STOPWORDS.contains(&bare.as_str()) {
            break;
        }
        words.pop();
    }
    Ok(join(&words, " "))
}

const LABEL_TAIL_STOPWORDS: &[&str] = &[
    "and", "or", "but", "that", "which", "with", "for", "to", "a", "an", "the", "of", "in", "on",
    "is", "are", "has", "have", "was", "were", "it", "its",
];

const DELIVERABLE_STOPWORDS: &[&str] = &[
    "that",
    "this",
    "with",
    "from",
    "into",
    "then",
    "them",
    "they",
    "have",
    "will",
    "must",
    "make",
    "also",
    "each",
    "when",
    "what",
    "your",
    "there",
    "which",
    "should",
    "implement",
    "implements",
    "add",
    "adds",
    "the",
    "and",
    "for",
    "its",
    "per",
];

/// The longest word worth searching for in a label, the first of equal length.
fn distinctive_term(label: &str) -> Result<Option<String>, JsError> {
    let parts = re!(r"[^a-z0-9]+", "u").split(&sb_js::to_lower_case(label))?;
    let mut longest: Option<String> = None;
    for word in parts {
        if len16(&word) >= 4
            && !DELIVERABLE_STOPWORDS.contains(&word.as_str())
            && longest.as_ref().is_none_or(|l| len16(&word) > len16(l))
        {
            longest = Some(word);
        }
    }
    Ok(longest)
}

/// "Pollen-bursts", "pollen bursts" and "pollenbursts" are the same word to a reader.
fn collapse_for_mention(text: &str) -> Result<String, JsError> {
    re!(r"[^a-z0-9]+", "gu").replace(&sb_js::to_lower_case(text), "")
}

pub fn draft_leaves_open_investigations(draft: Option<&JsString>) -> Result<bool, JsError> {
    let normalized = draft.map(trim).unwrap_or_default().to_string_lossy();
    if normalized.is_empty() {
        return Ok(false);
    }
    Ok(re!(
        r"^(?:#{1,6}\s*)?(?:remaining potential issues|potential issues|open investigations|possible causes|likely causes|next checks?)\b",
        "imu"
    )
    .test(&normalized)?
        || re!(
            r"\b(?:may|might|could|possibly|potential(?:ly)?|likely)\b.*\b(?:runtime|freeze|profiler|call stack|cpu usage|frame|performance|entity scan|memory)\b|\bif\b.{0,40}\b(?:continues|still happens|persists)\b",
            "iu"
        )
        .test(&normalized)?
        || re!(
            r"\b(?:inspect|check|profile|verify|confirm|investigat(?:e|ing))\b.*\b(?:profiler|call stack|cpu usage|runtime|frame|performance|freeze|entity scan|memory)\b",
            "iu"
        )
        .test(&normalized)?)
}

pub(crate) fn draft_claims_completion(draft: &JsString) -> Result<bool, JsError> {
    re!(
        r"\b(?:done|fixed|resolved|successful(?:ly)?|succeeded|complete(?:d)?|verified|root cause|tamamlandı|doğrulandı)\b",
        "iu"
    )
    .test(&draft.to_string_lossy())
}

/// The lower-cased text of the first eighty units, its space runs one space each.
pub(crate) fn summary_signature(summary: &JsString) -> JsString {
    crate::agents::autonomy::review_text::collapse_spaces(&lower(&summary.slice(0, Some(80))))
}
