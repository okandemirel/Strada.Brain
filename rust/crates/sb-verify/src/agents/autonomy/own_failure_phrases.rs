//! `agents/autonomy/own-failure-phrases.ts`: the success and continuation words that sit inside a
//! phrase about the run's own failure.
//!
//! Every text here is only ever matched, never shown, so it is Rust text.

use sb_js::JsError;

use crate::re::Pattern;

const OUTCOME_VERB: &str = r"(?:complete[d]?|fix(?:ed)?|resolve[d]?|implement(?:ed)?|deliver(?:ed)?|ship(?:ped)?|analy[sz]e[d]?|investigate[d]?|set\s+up|hook\s+up)";
const ADVERB: &str = r"(?:\s+(?:fully|yet|completely|entirely|actually|even))?";
const CANNOT: &str = r"(?:could\s+not|couldn'?t|cannot|can'?t)";
/// "unable to" and "not able to" in every tense and contraction.
const NOT_ABLE: &str = r"(?:(?:was|were|am|are)\s+(?:still\s+)?(?:unable|not\s+able)|(?:wasn't|weren't)\s+able|(?:have|has)\s+(?:still\s+)?(?:not\s+been\s+able|been\s+unable)|(?:haven't|hasn't)\s+been\s+able)\s+to";
/// Where a sentence of the report can open: also under a heading, a label, a blank line or a list
/// mark.
const REPORT_OPENING: &str = r"(?<=^\W*|[.!?:;][*_]*\s+|\n[ \t]*\n\W*|\n[ \t]*(?:[-*•]|\d+[.)])[ \t]+[*_]*|(?:^|\n)[ \t]*(?:#{1,6}[ \t]|\*\*)[^\n]*\n\W*)";
const WORK_ITEM: &str = "(?:task|work|request|crash|bug|error|issue|failure|build|problem|change|migration|refactor|test)s?";

/// "I …" or "we …" followed by any of [`NOT_ABLE`], "I'm not able to" included.
fn own_not_able() -> String {
    format!(
        r"\b(?:i|we)(?:\s+(?:still\s+)?{NOT_ABLE}|(?:'m|'re)\s+(?:still\s+)?(?:unable|not\s+able)\s+to)"
    )
}

/// "I could not …" in any of the ways the run says it of itself.
fn own_inability() -> String {
    format!(
        r"(?:{}|\b(?:i|we)\s+(?:{CANNOT}|failed\s+to|did\s+not|didn'?t))",
        own_not_able()
    )
}

/// "The task was not completed", "the bug isn't fixed": the thing asked for, stated as not done.
/// What follows the last alternative keeps history out ("was not fixed in the earlier patch").
fn not_done_source() -> String {
    format!(
        "{REPORT_OPENING}{}",
        concat!(
            r"(?:the|this)\s+(?:task|work|request|crash|bug|migration|refactor)\s+(?:still\s+)?",
            r"(?:(?:is|was|has|have|had|remains?)\s+(?:still\s+)?(?:not|never)|isn't|wasn't|hasn't)(?:\s+(?:been|yet|fully|completely|entirely|actually))*",
            r"\s+(?:completed?|fixed|resolved|implemented|delivered|finished)\b(?!\s+(?:until|unless|if|when|before|by)\b)",
            r"(?![^.!?\n]{0,60}\b(?:earlier|previous(?:ly)?|(?:it\s+is|it's)\s+now)\b)"
        )
    )
}

fn own_failure_phrase_source() -> String {
    let leads = [
        // "I could not …", "we were unable to …"
        own_inability(),
        // "Unable to …" opening a sentence
        format!(r"{REPORT_OPENING}(?:unable|failed)\s+to"),
        // "the crash could not be …"
        format!(r"\b{WORK_ITEM}\s+(?:still\s+)?{CANNOT}{ADVERB}\s+be"),
        // "the tests never completed", "the task is not complete"
        format!(
            r"\b{WORK_ITEM}\s+(?:(?:is|was|are|were|has|have|had|still)\s+)*(?:never|not)(?:\s+been)?"
        ),
    ];
    let mut alternatives: Vec<String> = leads
        .iter()
        .map(|lead| format!(r"{lead}{ADVERB}\s+{OUTCOME_VERB}\b"))
        .collect();
    alternatives.push(not_done_source());
    alternatives.join("|")
}

fn left_undone_source() -> String {
    format!(
        r"\bbut\s+(?:the\s+)?{WORK_ITEM}\s+(?:still\s+)?{CANNOT}{ADVERB}\s+be{ADVERB}\s+{OUTCOME_VERB}\b"
    )
}

/// What an inability can be about while the assigned work stands done: observing, checking or
/// showing it. A closed list on purpose.
const ASIDE_ACTIVITY: &str = concat!(
    // a search that came up empty, never "any way to fix it"
    r"(?:find|see|spot|detect|notice|observe|identify)\s+(?:anything|any|other|another|further|more|additional)\b(?!\s+(?:way|means)\b)",
    r"|(?:repro(?:duce)?|profile|benchmark|measure|hear|listen|watch|preview|judge|assess|inspect|confirm|verify|check|playtest|try|test|think\s+of|tell|say|guarantee|promise|rule\s+out)\b",
    r"|(?:attach|take|record|capture|include|upload)\s+(?:(?:a|any|the)\s+)?(?:screenshot|recording|video|screen\s+recording)s?\b",
    r"|have\s+(?:a|any)\s+way\s+(?:to|of)\s+(?:watch|see|hear|test|check|verify|run|play)\w*\b",
    // trying it on hardware that is not here
    r"|(?:run|see|play|open|launch|install)\s+(?:(?:it|this|that|them|the\s+[\w-]+)\s+)?on\s+(?:(?:a|an|the|any|real|actual|physical|older|other)\s+)*(?:device|phone|tablet|hardware|console|handset)s?\b"
);

/// An aside and the rest of its clause, which names only what the aside was about.
fn aside_statement_source() -> String {
    format!(
        r"{}(?:\s+manage\s+to)?(?:\s+(?:[a-z]+ly|yet|even|quite|still|just|ever))*\s+(?:{ASIDE_ACTIVITY})(?:(?!\b(?:i|we|but)\b)[^.!?;\n])*",
        own_inability()
    )
}

/// "I couldn't fix it that way, so I rewrote it": the other way in the same sentence.
fn worked_around_source() -> String {
    format!(
        r"{}(?:(?![.!?](?:\s|$))[\s\S])*?\b(?:so|instead),?\s+(?:i|we)\s+(?:rewrote|rebuilt|reworked|reimplemented|replaced|switched|swapped|implemented|wrote|built|used|moved|restructured)\b",
        own_inability()
    )
}

/// `normalized` (lower-cased) without the phrases that report the run's own failure.
pub fn without_own_failure_phrases(normalized: &str) -> Result<String, JsError> {
    re!(&own_failure_phrase_source(), "g").replace(normalized, " ")
}

/// "…, but the crash still could not be fixed": work was done, and what it was for was not.
pub(crate) fn left_undone() -> Pattern {
    re!(&left_undone_source(), "")
}

/// The draft saying the thing asked for is there, or the checks green.
fn draft_reports_delivery(normalized: &str) -> Result<bool, JsError> {
    any_matches(
        &[
            re!(r"^\W*(?:done|finished|complete)\b\s*(?:[.!:,;—-]|$)", ""),
            re!(
                r"\b(?:is|are)\s+(?:now\s+)?(?:finished|complete|done|working|in(?=\s*(?:[.;,!]|$)))(?![\w-])",
                ""
            ),
            re!(
                r"\bnow\s+(?:loads|works|compiles|builds|runs|renders|starts)\b",
                ""
            ),
        ],
        normalized,
    )
}

/// `patterns.some((pattern) => pattern.test(text))`.
pub(crate) fn any_matches(patterns: &[Pattern], text: &str) -> Result<bool, JsError> {
    for pattern in patterns {
        if pattern.test(text)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The thing asked for reported as there, or the checks as green.
pub fn reports_success(normalized: &str) -> Result<bool, JsError> {
    Ok(draft_reports_delivery(normalized)?
        || re!(
            r"\b(?:tests?|suite|build)\s+(?:all\s+)?(?:pass(?:es|ed)?\b|(?:is|are)\s+(?:now\s+|all\s+)?(?:green|passing)\b)",
            ""
        )
        .test(normalized)?)
}

/// `normalized` without the inabilities that leave the work done: an aside, or a way that was
/// given up for one that then succeeded. Only a draft that reports the work done has asides.
pub fn without_asides(
    normalized: &str,
    claims_work: impl Fn(&str) -> Result<bool, JsError>,
) -> Result<String, JsError> {
    let worked_around = re!(&worked_around_source(), "");
    let mut rest = normalized.to_owned();
    if let Some(found) = worked_around.exec(normalized)? {
        let matched = crate::re::group(&found, 0).unwrap_or_default();
        let after = found.index + sb_js::len16(&matched);
        if reports_success(&sb_js::slice16(normalized, after as i64, None))? {
            rest = worked_around.replace(normalized, " ")?;
        }
    }
    let without_statements = re!(&aside_statement_source(), "g").replace(&rest, " ")?;
    Ok(
        if reports_success(&without_statements)? || claims_work(&without_statements)? {
            without_statements
        } else {
            rest
        },
    )
}

/// Failure statements the word lists miss: contracted or elided "not able to", and "was not
/// completed".
pub(crate) fn undone_reports() -> [Pattern; 2] {
    fn elided() -> String {
        format!(
            r"{}\b|\b(?:i|we)\s+(?:did\s+not|didn't)\s+manage\s+to\b|{REPORT_OPENING}(?:(?:wasn't|was\s+not|haven't\s+been|have\s+not\s+been)\s+able\s+to|unable\s+to)\b",
            own_not_able()
        )
    }
    [re!(&elided(), ""), not_done()]
}

fn not_done() -> Pattern {
    re!(&not_done_source(), "")
}

/// Work may be reported and the thing it was for still be stated as not done.
pub fn states_left_undone(normalized: &str) -> Result<bool, JsError> {
    any_matches(&[left_undone(), not_done()], normalized)
}

/// A report as the patterns read it: lower-cased, with straight apostrophes.
pub fn normalize_report(text: &str) -> String {
    sb_js::to_lower_case(text).replace('\u{2019}', "'")
}
