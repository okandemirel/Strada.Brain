//! `agents/skill-knowledge-selection.ts`: which skills' bodies belong in this task's prompt, and
//! how much of one retrieved memory is carried.

use sb_contracts::skills::types::{SkillInject, SkillManifest, SkillStatus};
use sb_js::JsString;
use sb_js::number::number_to_string;

use crate::text::{includes, lower, trimmed};

/// What the selection reads of a skill entry.
pub trait SkillKnowledgeEntry {
    fn manifest(&self) -> &SkillManifest;
    fn status(&self) -> SkillStatus;
    fn body(&self) -> Option<&JsString>;
}

impl SkillKnowledgeEntry for sb_contracts::skills::types::SkillEntry {
    fn manifest(&self) -> &SkillManifest {
        &self.manifest
    }

    fn status(&self) -> SkillStatus {
        self.status
    }

    fn body(&self) -> Option<&JsString> {
        self.body.as_ref()
    }
}

/// An active skill with a body that this prompt did not call for.
#[derive(Clone, Debug, PartialEq)]
pub struct Withheld {
    pub name: String,
    pub chars: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SkillKnowledgeSelection<T> {
    pub included: Vec<T>,
    pub withheld: Vec<Withheld>,
}

fn mentions(prompt: &JsString, needle: &JsString) -> bool {
    let needle = lower(&trimmed(needle));
    !needle.is_empty() && includes(prompt, &needle)
}

pub fn select_skill_knowledge<T: SkillKnowledgeEntry + Clone>(
    entries: &[T],
    prompt: &JsString,
) -> SkillKnowledgeSelection<T> {
    let haystack = lower(prompt);
    let mut selection = SkillKnowledgeSelection {
        included: Vec::new(),
        withheld: Vec::new(),
    };
    for skill in entries {
        let Some(body) = skill.body().filter(|b| !b.is_empty()) else {
            continue;
        };
        if skill.status() != SkillStatus::Active {
            continue;
        }
        let manifest = skill.manifest();
        let wanted = manifest.inject == Some(SkillInject::Always)
            || mentions(&haystack, &manifest.name.as_str().into())
            || manifest
                .triggers
                .iter()
                .flatten()
                .any(|t| mentions(&haystack, t));
        if wanted {
            selection.included.push(skill.clone());
        } else {
            selection.withheld.push(Withheld {
                name: manifest.name.clone(),
                chars: body.len() as f64,
            });
        }
    }
    selection
}

/// How much of one retrieved memory the "Relevant Memory" layer may carry.
pub const MAX_MEMORY_ENTRY_CHARS: f64 = 1_200.0;

pub fn clamp_memory_entry(content: &JsString, max: f64) -> JsString {
    let length = content.len() as f64;
    if length <= max {
        return content.clone();
    }
    // `slice(0, max)`: a negative end counts from the end, `NaN` is 0.
    let mut out = content.slice(0, Some(if max.is_nan() { 0 } else { max.trunc() as i64 }));
    out.push_str("\n… (");
    out.push_str(&number_to_string(length - max));
    out.push_str(" more chars in memory)");
    out
}
