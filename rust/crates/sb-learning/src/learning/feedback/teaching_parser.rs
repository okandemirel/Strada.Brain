//! `learning/feedback/teaching-parser.ts`: explicit teaching intent, its content and scope hint.

use std::cell::RefCell;

use sb_contracts::learning::types::ScopeType;

use super::turkish_letters::fold_turkish_letters;

#[derive(Clone, Debug, PartialEq)]
pub struct TeachingResult {
    pub content: String,
    pub scope: Option<ScopeType>,
}

// Keywords (English, then Turkish without Turkish letters), their spaces read as `\s+`.
const KEYWORDS: &str = r"remember|learn|note|memorize|hatirla|ogren|not\s+et|unutma";

fn compiled(source: &str, flags: &str) -> Option<RefCell<sb_js::Regex>> {
    sb_js::Regex::new(source, flags).ok().map(RefCell::new)
}

thread_local! {
    static TEACHING: Option<RefCell<sb_js::Regex>> = compiled(
        &format!(r"^(?:{KEYWORDS})(?::\s*|\s+that\s+)(.+)"), "is");
    static DETECTION: Option<RefCell<sb_js::Regex>> = compiled(
        &format!(r"^(?:{KEYWORDS})(?:\s*:|\s+that\s)"), "i");
    static PREFERS: Option<RefCell<sb_js::Regex>> = compiled(r"\bi prefer\b", "");
    static MINE: Option<RefCell<sb_js::Regex>> = compiled(r"\bmy ", "");
    static IN_PROJECT: Option<RefCell<sb_js::Regex>> = compiled(r"\bin this project\b", "");
    static THIS_REPO: Option<RefCell<sb_js::Regex>> = compiled(r"\bthis repo\b", "");
}

fn test(
    pattern: &'static std::thread::LocalKey<Option<RefCell<sb_js::Regex>>>,
    text: &str,
) -> bool {
    pattern.with(|p| {
        p.as_ref()
            .is_some_and(|p| p.borrow_mut().test(text).unwrap_or(false))
    })
}

/// `TeachingParser`.
pub struct TeachingParser;

impl TeachingParser {
    /// Whether the text starts with a teaching keyword and a colon or "that".
    pub fn is_teaching_intent(text: &str) -> bool {
        !text.is_empty() && test(&DETECTION, &fold_turkish_letters(sb_js::trim(text)))
    }

    pub fn parse(text: &str) -> TeachingResult {
        let trimmed = sb_js::trim(text);
        let folded = fold_turkish_letters(trimmed);
        // Matched on the folded text, cut from the original: the content keeps its own letters.
        let captured = TEACHING.with(|p| {
            let found = p.as_ref()?.borrow_mut().exec(&folded).ok().flatten()?;
            let group = |i: usize| found.groups.get(i)?.as_deref().map(sb_js::len16);
            Some(group(0)? - group(1)?)
        });
        let content = match captured {
            Some(at) => sb_js::trim(&sb_js::slice16(trimmed, at as i64, None)).to_owned(),
            None => trimmed.to_owned(),
        };
        let scope = detect_scope(&content);
        TeachingResult { content, scope }
    }
}

fn detect_scope(content: &str) -> Option<ScopeType> {
    let lower = sb_js::to_lower_case(content);
    if test(&PREFERS, &lower) || test(&MINE, &lower) {
        return Some(ScopeType::User);
    }
    if test(&IN_PROJECT, &lower) || test(&THIS_REPO, &lower) {
        return Some(ScopeType::Project);
    }
    None
}
