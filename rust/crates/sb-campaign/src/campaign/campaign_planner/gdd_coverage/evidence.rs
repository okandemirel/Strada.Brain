//! What a milestone measured, and whether a measured line is evidence about a requirement.

use sb_acceptance::campaign::requirement_identity::{
    measured_content, requirement_text, stem_word,
};
use sb_js::{JsError, JsString, trim_units};
use sb_values::campaign::campaign_planner::{REQUIREMENT_STOPWORDS, stems_of};

use crate::re::{Rx, js_regex};
use crate::units::{lossy, sl, units};

pub use sb_values::campaign::campaign_planner::requirement_tokens;

/// Words that are about the suite, not about any feature, before their stems are taken.
const SUITE_WORDS: &[&str] = &[
    "tüm",
    "bütün",
    "her",
    "testler",
    "testleri",
    "testlerin",
    "geçmeli",
    "geçiyor",
    "geçti",
    "yeşil",
    "takım",
    "all",
    "ganz",
    "testfäll",
    "bestehen",
    "grün",
    "toda",
    "todo",
    "prueba",
    "pasan",
    "verd",
    "tou",
    "tout",
    "réussissent",
    "vert",
    "test",
    "suit",
    "unit",
    "playmod",
    "editmod",
    "green",
    "pass",
    "run",
    "unfilter",
    "whol",
    "full",
    "entir",
    "complet",
    "coverag",
    "cover",
    "clean",
    "every",
    "ran",
    "play",
    "mod",
    "edit",
    "th",
    "and",
    "for",
    "ar",
    "our",
    "it",
    "cas",
];
const SUITE_PREDICATE_ROOTS: &[&str] = &[
    "all",
    "alle",
    "whol",
    "entir",
    "everi",
    "every",
    "complet",
    "ganz",
    "tüm",
    "bütün",
    "tod",
    "tous",
    "tout",
    "tutt",
    "sämtlich",
    "pass",
    "pasa",
    "pasar",
    "passa",
    "geç",
    "başar",
    "besteh",
    "bestand",
    "erfolg",
    "réuss",
    "reuss",
    "succ",
    "green",
    "grün",
    "verd",
    "vert",
    "yeşil",
    "must",
    "shall",
    "should",
    "olmalı",
    "olmasi",
    "olması",
    "doiv",
    "deb",
    "muss",
    "müss",
    "soll",
    "test",
    "suite",
    "prueb",
    "testfäll",
    "testler",
    "playmod",
    "editmod",
];
const MAX_INFLECTION_LENGTH: usize = 3;

js_regex!(NEGATIVE_0, r#"\bnot\s+met\b"#, "i");
js_regex!(NEGATIVE_1, r#"\bnot\s+measured\b"#, "i");
js_regex!(NEGATIVE_2, r#"\bno\s+trace\s+in\s+code\b"#, "i");
js_regex!(NEGATIVE_3, r#"\b0\s+of\s+\d"#, "");
js_regex!(
    NEGATIVE_4,
    r#"\b0\s+(?:\S+\s+){1,3}in\s+the\s+shipped\s+scenes\b"#,
    "i"
);
js_regex!(NEGATIVE_5, r#"\brefusal\s+stands\b"#, "i");
js_regex!(
    NEGATIVE_6,
    r#"\bnone\s+of\s+its\s+rows\s+could\s+be\s+read\b"#,
    "i"
);
js_regex!(NEGATIVE_7, r#"\bstopped\s+part-way\b"#, "i");
js_regex!(NEGATIVE_8, r#"\bcannot\s+be\s+run\b"#, "i");
js_regex!(
    NEGATIVE_9,
    r#"\bnever\s+(?:played|reached|published|ran)\b"#,
    "i"
);
const NEGATIVE_MEASUREMENT_RES: [&crate::re::Key; 10] = [
    &NEGATIVE_0,
    &NEGATIVE_1,
    &NEGATIVE_2,
    &NEGATIVE_3,
    &NEGATIVE_4,
    &NEGATIVE_5,
    &NEGATIVE_6,
    &NEGATIVE_7,
    &NEGATIVE_8,
    &NEGATIVE_9,
];

js_regex!(LETTERS_RE, r"^\p{L}*$", "u");
js_regex!(DIGIT_LETTER_RE, r"(\p{N})(\p{L})", "gu");
js_regex!(DIGIT_RE, r"\d", "u");
js_regex!(
    VERDICT_TAIL_RE,
    r":\s*(?:absent|missing|no milestone implemented it).*$",
    "i"
);
js_regex!(
    CONTENT_RE,
    r"[A-Za-z0-9_\-]+\/[A-Za-z0-9_\-.]+|\b[A-Za-z0-9_\-]+\.(?:cs|unity|asset|prefab|png|json|md|shader|mat|asmdef|cginc|hlsl|wav|mp3|ogg|ts)\b|\b[A-Z][A-Za-z0-9_]*(?:\.[A-Z][A-Za-z0-9_]*)+\b",
    ""
);

/// A word that reports on the suite rather than naming a feature.
fn is_suite_predicate_word(stem: &str) -> Result<bool, JsError> {
    if SUITE_WORDS.iter().any(|word| stem_word(word) == stem) {
        return Ok(true);
    }
    for root in SUITE_PREDICATE_ROOTS {
        if let Some(inflection) = stem.strip_prefix(root)
            && sb_js::len16(inflection) <= MAX_INFLECTION_LENGTH
            && LETTERS_RE.test(&units(inflection))?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The stems of a text with a boundary inserted after every digit, so a version glued to the
/// next word is its own piece.
fn version_parts(text: &str) -> Result<Vec<String>, JsError> {
    Ok(stems_of(&lossy(
        &DIGIT_LETTER_RE.sub(&units(text), "$1 $2")?,
    )))
}

fn is_stopword(word: &str) -> bool {
    REQUIREMENT_STOPWORDS.contains(&word)
}

/// Is this measured line evidence about this requirement, not merely a measured line?
///
/// # Errors
///
/// A pattern that runs out of V8's stack.
pub fn quote_is_about(requirement: &str, fact: &str) -> Result<bool, JsError> {
    let line = sb_js::trim(fact);
    if line.starts_with("suite:") {
        // A suite-only requirement: once the suite words are removed nothing distinctive
        // remains.
        let text = VERDICT_TAIL_RE.sub(&units(requirement), "")?;
        let stems: Vec<String> = stems_of(&lossy(&text))
            .into_iter()
            .filter(|w| {
                !is_stopword(w) && !is_stopword(&format!("{w}e")) && !is_stopword(&format!("{w}s"))
            })
            .collect();
        // The subject must be the suite itself, in whatever language it is named.
        let suite_words: Vec<String> = [
            "test",
            "tests",
            "suite",
            "playmode",
            "editmode",
            "testler",
            "testleri",
            "testlerin",
            "testfälle",
            "pruebas",
        ]
        .iter()
        .map(|w| stem_word(w))
        .collect();
        let mentions_suite = stems.iter().any(|w| {
            suite_words.contains(w)
                || w.starts_with("test")
                || w.starts_with("prueb")
                || w.starts_with("suite")
        });
        if !mentions_suite {
            return Ok(false);
        }
        for stem in &stems {
            if !is_suite_predicate_word(stem)? {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    let tokens = requirement_tokens(requirement);
    if tokens.is_empty() {
        return Ok(false);
    }
    let fact_stems = stems_of(&measured_content(line)?);
    // A versioned name is not its fragment: when the requirement names a version, the evidence
    // must name that one.
    let mut required = Vec::new();
    for token in &tokens {
        for part in version_parts(token)? {
            if DIGIT_RE.test(&units(&part))? {
                required.push(part);
            }
        }
    }
    if !required.is_empty() {
        let named = version_parts(&measured_content(line)?)?;
        if !required.iter().any(|t| named.contains(t)) {
            return Ok(false);
        }
    }
    Ok(tokens.iter().any(|t| fact_stems.contains(t)))
}

/// Does this line name any content (a path, a file, a type), as against a count of files and a
/// hash?
///
/// # Errors
///
/// A pattern that runs out of V8's stack.
pub fn names_content(line: &[u16]) -> Result<bool, JsError> {
    CONTENT_RE.test(line)
}

/// Does this measured line report the absence of what it names?
///
/// # Errors
///
/// A pattern that runs out of V8's stack.
pub fn says_it_is_not_there(line: &[u16]) -> Result<bool, JsError> {
    for re in NEGATIVE_MEASUREMENT_RES {
        if re.test(line)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// One milestone's measured evidence.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EvidenceBearingMilestone {
    pub status: Option<String>,
    pub test_verdict: Option<JsString>,
    pub test_verdict_unfiltered: Option<bool>,
    pub commit_note: Option<JsString>,
    pub structure_findings: Option<Vec<JsString>>,
    pub gdd_claims: Option<Vec<JsString>>,
}

fn line(label: &str, text: &[u16]) -> JsString {
    let mut out = JsString::from(label);
    out.push(&JsString::from_units(text.to_vec()));
    out
}

/// What a milestone measured, for an auditing model to read: never its title or its plan.
fn milestone_facts(m: &EvidenceBearingMilestone) -> Vec<JsString> {
    let mut facts = Vec::new();
    if let Some(status) = m.status.as_deref().filter(|s| !s.is_empty()) {
        facts.push(JsString::from(format!("status: {status}").as_str()));
    }
    if let Some(verdict) = m.test_verdict.as_ref().filter(|v| !v.is_empty()) {
        let mut fact = line("suite: ", sl(verdict.units(), 0, 160));
        fact.push_str(if m.test_verdict_unfiltered == Some(true) {
            " (unfiltered)"
        } else {
            " (FILTERED or unknown scope)"
        });
        facts.push(fact);
    }
    if let Some(note) = m.commit_note.as_ref().filter(|n| !n.is_empty()) {
        facts.push(line("landed: ", sl(note.units(), 0, 400)));
    }
    for finding in m.structure_findings.iter().flatten().take(3) {
        facts.push(line("shipped tree: ", sl(finding.units(), 0, 160)));
    }
    for claim in m.gdd_claims.iter().flatten().take(3) {
        facts.push(line("document numbers: ", sl(claim.units(), 0, 160)));
    }
    facts
}

fn starts_with(text: &JsString, prefix: &str) -> bool {
    text.units().starts_with(&units(prefix))
}

/// The facts a verdict may quote to close a requirement.
fn quotable_facts(m: &EvidenceBearingMilestone) -> Result<Vec<JsString>, JsError> {
    let mut out = Vec::new();
    for fact in milestone_facts(m) {
        let keep = if starts_with(&fact, "status: ") {
            false
        } else if starts_with(&fact, "suite: ") {
            crate::units::includes(fact.units(), "(unfiltered)")
        } else if says_it_is_not_there(fact.units())? {
            // A measurement of absence is not evidence of presence.
            false
        } else if starts_with(&fact, "landed: ") {
            // A commit note that names no content closes nothing.
            names_content(fact.units())?
        } else {
            true
        };
        if keep {
            out.push(fact);
        }
    }
    Ok(out)
}

/// Every measured line a verdict may quote, across the ladder.
///
/// # Errors
///
/// A pattern that runs out of V8's stack.
pub fn quotable_facts_of<'a>(
    milestones: impl IntoIterator<Item = &'a EvidenceBearingMilestone>,
) -> Result<Vec<JsString>, JsError> {
    let mut out = Vec::new();
    for m in milestones {
        out.extend(quotable_facts(m)?);
    }
    Ok(out)
}

/// The measured line that closes this requirement, or `None` when none of them is about it.
///
/// # Errors
///
/// A pattern that runs out of V8's stack.
pub fn closing_fact<'a>(
    requirement: &JsString,
    facts: &'a [JsString],
) -> Result<Option<&'a JsString>, JsError> {
    let text = requirement_text(requirement)?.to_string_lossy();
    for fact in facts {
        if quote_is_about(&text, &fact.to_string_lossy())? {
            return Ok(Some(fact));
        }
    }
    Ok(None)
}

/// The lines of one milestone in the audit's summary. The worker's own report travels for
/// context and is kept out of the quotable record.
pub(super) fn milestone_evidence(
    m: &EvidenceBearingMilestone,
    result_excerpt: Option<&JsString>,
) -> JsString {
    let mut facts = milestone_facts(m);
    if let Some(excerpt) = result_excerpt.filter(|r| !r.is_empty()) {
        facts.push(line("report: ", sl(excerpt.units(), 0, 300)));
    }
    if facts.is_empty() {
        return JsString::from("\n   (no evidence recorded)");
    }
    let mut out = JsString::new();
    for fact in facts {
        out.push_str("\n   ");
        out.push(&fact);
    }
    out
}

/// `trim()` on a text of the record.
pub(super) fn trimmed(text: &[u16]) -> Vec<u16> {
    trim_units(text).to_vec()
}
