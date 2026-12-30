//! Where the clauses and sentences of a text begin and end.

use sb_js::JsError;

use super::lexicon::{CLAUSE_BREAK_RE, ENDS_ITS_CLAUSE_RE, SENTENCE_BREAK_RE};
use super::scanner::{Reading, Text, count_below};
use crate::re::{Rx, js_regex};
use crate::units::{rest, sl};

js_regex!(STOP_RE, r"[.!?]", "u");
js_regex!(TRAILING_STOP_RE, r#"[.!?]["'\x60”’)\]]*$"#, "u");

/// Where the clause that `at` stands in begins: after the last break before it, a stop just
/// before it included.
pub(crate) fn clause_start(
    reading: &mut Reading,
    prose: &Text,
    at: usize,
) -> Result<usize, JsError> {
    let found = reading.matches_of(prose, &CLAUSE_BREAK_RE)?;
    let last = count_below(&found.end, at + 1);
    let start = last
        .checked_sub(1)
        .and_then(|i| found.end.get(i).copied())
        .unwrap_or(0);
    if at > start && STOP_RE.test(sl(prose, at - 1, at))? {
        return Ok(at);
    }
    Ok(start)
}

/// Where the sentence that `at` stands in begins.
pub(crate) fn sentence_start(
    reading: &mut Reading,
    prose: &Text,
    at: usize,
) -> Result<usize, JsError> {
    let found = reading.matches_of(prose, &SENTENCE_BREAK_RE)?;
    let last = count_below(&found.end, at + 1);
    let start = last
        .checked_sub(1)
        .and_then(|i| found.end.get(i).copied())
        .unwrap_or(0);
    let from = start.max(at.saturating_sub(16));
    Ok(match TRAILING_STOP_RE.exec(sl(prose, from, at))? {
        Some(stop) => from + stop.index + 1,
        None => start,
    })
}

pub(crate) fn sentence_before(
    reading: &mut Reading,
    prose: &Text,
    at: usize,
) -> Result<Vec<u16>, JsError> {
    let start = sentence_start(reading, prose, at)?;
    Ok(sl(prose, start, at).to_vec())
}

pub(crate) fn ends_its_clause(after: &[u16]) -> Result<bool, JsError> {
    ENDS_ITS_CLAUSE_RE.test(after)
}

/// Where a document stands.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Span {
    pub(crate) at: usize,
    pub(crate) end: usize,
}

js_regex!(OPEN_PAREN_RE, r"\([^()]*$", "");
js_regex!(CLOSE_PAREN_RE, r#"^["'\x60”’>]*\)"#, "");

/// …and a document inside a parenthesis is followed by the bracket that closes it: "(P)", never
/// "(P, step 4 fails)".
pub(crate) fn document_ends_its_clause(text: &[u16], doc: Span) -> Result<bool, JsError> {
    let after = rest(text, doc.end);
    if !OPEN_PAREN_RE.test(sl(text, doc.at.saturating_sub(300), doc.at))? {
        return ends_its_clause(after);
    }
    match CLOSE_PAREN_RE.exec(after)? {
        Some(close) => ends_its_clause(rest(after, close.end)),
        None => Ok(false),
    }
}
