//! `skills/skill-entry-point.ts`: one rule for the trust scan and the loader on which file of a
//! skill is its code.

use sb_js::to_upper_case;
use sb_js::unicode::{Form, normalize};

/// The file names the loader imports, in order of preference.
pub const SKILL_ENTRY_POINTS: [&str; 2] = ["index.ts", "index.js"];

/// The names joined as a message words them.
pub fn entry_points(separator: &str) -> String {
    SKILL_ENTRY_POINTS.join(separator)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillEntryPointMatch {
    /// The name exactly as the listing has it.
    pub name: String,
    /// Whether it is exactly one of [`SKILL_ENTRY_POINTS`].
    pub exact: bool,
}

/// "The same name" on a file system that folds case.
fn fold_key(name: &str) -> String {
    to_upper_case(&normalize(name, Form::Nfkc))
}

/// An exact name wins; otherwise a name that differs only in case is returned as inexact, so
/// that the scan counts it as code and the loader refuses it.
pub fn find_skill_entry_point<S: AsRef<str>>(file_names: &[S]) -> Option<SkillEntryPointMatch> {
    let wanted = SKILL_ENTRY_POINTS
        .iter()
        .find(|wanted| file_names.iter().any(|n| n.as_ref() == **wanted));
    if let Some(name) = wanted {
        return Some(SkillEntryPointMatch {
            name: (*name).to_owned(),
            exact: true,
        });
    }
    let folded: Vec<String> = SKILL_ENTRY_POINTS.iter().map(|n| fold_key(n)).collect();
    file_names
        .iter()
        .map(AsRef::as_ref)
        .find(|name| folded.contains(&fold_key(name)))
        .map(|name| SkillEntryPointMatch {
            name: name.to_owned(),
            exact: false,
        })
}
