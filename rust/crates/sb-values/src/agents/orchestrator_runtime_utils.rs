//! `QUOTA_LIMIT_RE`, `TEST_FAILURE_RE` and `holdsNoAnswer` of
//! `agents/orchestrator-runtime-utils.ts`.

use sb_js::{JsString, Regex};

use super::leaked_reasoning::strip_leaked_reasoning;

js_regex!(QUOTA, "quota|limit|billing|cycle|exceeded|usage", "i");
js_regex!(
    TEST_FAILURE,
    r"\btest\w*.*fail\w*\b|\bassert\w*.*fail\w*\b|\bexpect\b.*\breceived\b",
    "i"
);

/// `QUOTA_LIMIT_RE`.
pub fn quota_limit_re() -> Regex {
    QUOTA.with_borrow(Clone::clone)
}

/// `TEST_FAILURE_RE`.
pub fn test_failure_re() -> Regex {
    TEST_FAILURE.with_borrow(Clone::clone)
}

/// `holdsNoAnswer`. `text` is `None` where the response's `text` is no string; `tool_calls` is
/// 0 where `toolCalls` is no array.
pub fn holds_no_answer(text: Option<&JsString>, tool_calls: usize) -> bool {
    let has_text = text
        .map(|text| strip_leaked_reasoning(Some(text)))
        .is_some_and(|visible| !visible.reasoning_only && !visible.text.is_empty());
    !has_text && tool_calls == 0
}
