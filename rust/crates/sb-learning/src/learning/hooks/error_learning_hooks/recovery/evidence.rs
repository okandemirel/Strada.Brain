//! What a run used, and whether "the rest misfired" is a fact.

use std::cell::RefCell;

use sb_contracts::learning::hooks::error_learning_hooks::ResolutionContext;
use sb_contracts::learning::types::InstinctStatus;
use sb_js::JsString;
use sb_js::jsre::{self, RegExp};

use super::hooks::{ErrorLearningHooks, Result};
use crate::learning::storage::learning_storage::InstinctFilter;
use crate::text::{includes, lower, trimmed};

/// Shortest action text an identity match may be built from: a two-word action is a substring
/// of half the resolutions ever written.
const MIN_ACTION_MATCH_CHARS: usize = 12;

/// What the run used.
pub(super) struct ApplicationEvidence {
    /// Ids the run demonstrably applied.
    pub(super) applied: Vec<String>,
    /// True when something said what was used, so a rule shown and absent from `applied` is a
    /// demonstrated trigger misfire.
    pub(super) demonstrated: bool,
}

/// Statuses a rule can be recognized as applied in.
fn matchable(status: &InstinctStatus) -> bool {
    matches!(
        status.as_str(),
        "active" | "proposed" | "evolved" | "permanent" | "cooling"
    )
}

thread_local! {
    static QUOTES: RefCell<Option<[RegExp; 3]>> = const { RefCell::new(None) };
}

/// Actions compared as meaning-bearing text, not as raw strings.
fn normalize_action(action: &JsString) -> JsString {
    let lowered = lower(action);
    let replaced = QUOTES.with(|cell| {
        let mut patterns = cell.borrow_mut();
        let [quotes, spaces, punctuation] = patterns.get_or_insert_with(|| {
            [r#"[`"'*_]"#, r"\s+", r"[.!,;:]+$"].map(|source| {
                let source: Vec<u16> = source.encode_utf16().collect();
                // The patterns are those of the original.
                #[allow(clippy::expect_used)]
                RegExp::new(&source, "g").expect("a pattern of the original compiles")
            })
        });
        let text = jsre::replace(lowered.units(), quotes, &[]);
        let text = jsre::replace(&text, spaces, &[u16::from(b' ')]);
        jsre::replace(&text, punctuation, &[])
    });
    trimmed(&JsString::from_units(replaced))
}

impl ErrorLearningHooks {
    /// Only the caller's own report can create a penalty; a resolution whose text is a rule's
    /// action identifies a rule to reinforce and nothing else.
    pub(super) fn application_evidence(
        &self,
        resolution: &ResolutionContext,
    ) -> Result<ApplicationEvidence> {
        if let Some(ids) = &resolution.applied_instinct_ids {
            let raw: Vec<&str> = ids.iter().map(|id| sb_js::trim(id)).collect();
            // Complete means every id can be checked against what was shown: an unknown or a
            // blank one makes the report unusable, not empty.
            let mut usable = Vec::new();
            for id in &raw {
                if !id.is_empty() && self.inner.storage.get_instinct(id)?.is_some() {
                    usable.push((*id).to_owned());
                }
            }
            let demonstrated = usable.len() == raw.len();
            return Ok(ApplicationEvidence {
                applied: usable,
                demonstrated,
            });
        }
        // A match of wording is a guess about what was used; only a report is knowledge.
        let action = normalize_action(&resolution.action);
        let mut applied = Vec::new();
        if action.len() >= MIN_ACTION_MATCH_CHARS {
            let instincts = self.inner.storage.get_instincts(&InstinctFilter {
                with_embedding: Some(false),
                ..Default::default()
            })?;
            applied = instincts
                .iter()
                .filter(|i| matchable(&i.status))
                .find(|i| {
                    let candidate = normalize_action(&i.action);
                    candidate.len() >= MIN_ACTION_MATCH_CHARS
                        && (includes(&action, &candidate) || includes(&candidate, &action))
                })
                .map(|i| i.id.clone())
                .into_iter()
                .collect();
        }
        Ok(ApplicationEvidence {
            applied,
            demonstrated: false,
        })
    }
}
