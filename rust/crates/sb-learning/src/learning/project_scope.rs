//! `learning/project-scope.ts`: pure helpers for project-scope fingerprint comparison.

use std::sync::LazyLock;

use sb_js::{JsString, Regex};

/// The patterns are constants that compile; `None` would mean a fault in the engine.
fn matches(pattern: &'static LazyLock<Option<std::sync::Mutex<Regex>>>, text: &JsString) -> bool {
    let Some(regex) = pattern.as_ref() else {
        return false;
    };
    let mut regex = regex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    regex.test_js(text).unwrap_or(false)
}

static WORD_CHAR: LazyLock<Option<std::sync::Mutex<Regex>>> = LazyLock::new(|| {
    Regex::new(r"[\p{L}\p{N}_]", "u")
        .ok()
        .map(std::sync::Mutex::new)
});

/// `folder.replace(/[^\p{L}\p{N}]+/gu, "_")`.
fn fold_punctuation(folder: &str) -> String {
    static RUNS: LazyLock<Option<std::sync::Mutex<Regex>>> = LazyLock::new(|| {
        Regex::new(r"[^\p{L}\p{N}]+", "gu")
            .ok()
            .map(std::sync::Mutex::new)
    });
    let Some(regex) = RUNS.as_ref() else {
        return folder.to_owned();
    };
    let mut regex = regex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    regex
        .replace(folder, "_")
        .unwrap_or_else(|_| folder.to_owned())
}

/// The scope fingerprint of a project root: "root" and the path's folders, lowercased and
/// space-separated, cut to 220 UTF-16 units (which can split a surrogate pair).
pub fn create_project_scope_fingerprint(project_path: Option<&str>) -> Option<JsString> {
    let trimmed = sb_js::trim(project_path?);
    if trimmed.is_empty() {
        return None;
    }
    let lowered = sb_js::to_lower_case(trimmed);
    let mut out = String::from("root");
    for folder in lowered.split(['\\', '/']) {
        let folder = fold_punctuation(folder);
        if !folder.is_empty() {
            out.push(' ');
            out.push_str(&folder);
        }
    }
    Some(JsString::from(out).slice(0, Some(220)))
}

fn trimmed(text: Option<&JsString>) -> Option<JsString> {
    let units = sb_js::trim_units(text?.units());
    (!units.is_empty()).then(|| JsString::from_units(units.to_vec()))
}

/// True when the two fingerprints are the same project scope, or one is a parent scope of the
/// other. Absent or blank values give false.
pub fn project_scope_matches(
    artifact_fingerprint: Option<&JsString>,
    runtime_fingerprint: Option<&JsString>,
) -> bool {
    let (Some(left), Some(right)) = (trimmed(artifact_fingerprint), trimmed(runtime_fingerprint))
    else {
        return false;
    };
    left == right || is_scope_prefix(&right, &left) || is_scope_prefix(&left, &right)
}

/// `charAt(i)`: one UTF-16 unit, or nothing.
fn char_at(text: &JsString, index: Option<usize>) -> JsString {
    let unit = index.and_then(|i| text.units().get(i)).copied();
    JsString::from_units(unit.into_iter().collect())
}

/// `prefix` opens `value` and ends on a word boundary.
fn is_scope_prefix(prefix: &JsString, value: &JsString) -> bool {
    if !value.units().starts_with(prefix.units()) {
        return false;
    }
    let length = prefix.units().len();
    !matches(&WORD_CHAR, &char_at(prefix, length.checked_sub(1)))
        || !matches(&WORD_CHAR, &char_at(value, Some(length)))
}
