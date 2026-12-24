//! `campaign/negation-scope.ts`: does a negation govern a phrase, or only stand near it?

use sb_js::JsString;

use crate::js_regex::{replace, split, test};

/// What the phrase is: a comparison, a verb that is itself the instruction, or the means of one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Governed {
    Bound,
    Verb,
    Method,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Negation {
    pub negated: bool,
    /// The denial stands directly against the phrase.
    pub adjacent: bool,
}

js_regex!(
    SCOPE_BREAK_RE,
    r"[.;:!?\n,()\[\]|—–]|\d|(?<![\p{L}])(?:and|but|so|still|just|if|when|while|unless|who|that|which|where|because|then|until|ve|ama|und|aber|pero|mais)(?![\p{L}])",
    "giu"
);
js_regex!(
    NEGATOR_RE,
    r"^(?:not|no|never|cannot|without|nor|neither|avoid(?:s|ing)?|nicht|nie|niemals|kein\p{L}*|nunca|jamás|sin|pas|jamais|sans|\p{L}+n['’]t)$",
    "iu"
);
js_regex!(
    AUXILIARY_RE,
    r"^(?:be|been|being|is|are|am|was|were|do|does|did|have|has|had|can|could|may|might|must|shall|should|will|would)$",
    "iu"
);
js_regex!(
    PASSED_OVER_RE,
    r"^(?:ever|even|actually|really|again|also|yet|now|\p{L}+ly|need(?:s|ed)?|try|tries|want(?:s)?|going|able|allowed|supposed|forced|required|permitted|expected|acceptable|okay|ok|possible|attempt|plan|bother|to)$",
    "iu"
);
js_regex!(
    PREPOSITION_RE,
    r"^(?:at|for|with|by|in|on|of|into|onto|past|up|down|from|back|out|off|away|around)$",
    "iu"
);
js_regex!(
    DETERMINER_RE,
    r"^(?:a|an|the|your|its|their|his|her|our|this|these|those|any|each)$",
    "iu"
);
js_regex!(
    TAKES_THE_COUNTED_RE,
    r"^(?:contain|include|hold|show|feature|spawn|keep|offer|leave|give|put|place|require|make|create|add|use|have|see|watch|face|display)(?:s|d|ed|ing)?$",
    "iu"
);
js_regex!(CAUSATIVE_RE, r"^(?:let(?:s|ting)?|allow(?:s|ing)?)$", "iu");
js_regex!(
    HANDS_ON_A_TASK_RE,
    r"^(?:ask|tell|instruct|order|expect|require|force|allow|let|want|get|advise|prompt|offer|suggest|attempt|try|plan|bother|need)(?:s|ed|ing)?$",
    "iu"
);
js_regex!(
    ASIDE_RE,
    r"(?<![\p{L}])(not|never|cannot|\p{L}+n['’]t|must|should|can|may|will)\s*,\s*(?:at|in|on|under|for|even|ever|however|by|during|with|regardless)(?![\p{L}])(?:(?!(?<![\p{L}])(?:run|call|use|invoke|execute)(?![\p{L}]))[^,.;:!?\n\d]){0,40},",
    "giu"
);
js_regex!(
    BEFORE_A_SUBJECT_RE,
    r"^(?:there|is|are|be|will|must|should|can|may|shall|would|could)$",
    "iu"
);
js_regex!(HAVE_RE, r"^(?:have|has)$", "iu");
js_regex!(NAMED_SET_RE, r"^(?:the|these|those)$", "iu");
js_regex!(OR_RE, r"^(?:or|nor)$", "iu");
js_regex!(TO_RE, r"^to$", "iu");
js_regex!(OF_THAN_RE, r"^(?:of|than)$", "iu");
js_regex!(NO_RE, r"^no$", "iu");
js_regex!(WITHOUT_RE, r"^without$", "iu");
js_regex!(ING_RE, r"ing$", "iu");
js_regex!(RELATIVE_RE, r"^(?:who|that|which)$", "iu");
js_regex!(
    ANY_TIME_RE,
    r",?\s*\b(?:at\s+any\s+(?:point|time)|under\s+any\s+circumstances|for\s+any\s+reason)\b\s*,?",
    "giu"
);
js_regex!(
    NEVER_RE,
    r"\b(?:under\s+no\s+circumstances|at\s+no\s+(?:point|time)|on\s+no\s+account|in\s+no\s+case)\b",
    "giu"
);
js_regex!(AVOID_RE, r"\b(?:instead\s+of|rather\s+than)\b", "giu");
js_regex!(NOT_ONLY_RE, r"\bnot\s+(?:only|just)\b", "giu");
js_regex!(TOOL_NAME_RE, r#"[`'"*]*\bunity_[a-z0-9_]+[`'"*]*"#, "giu");
js_regex!(WORD_BREAK_RE, r"[^\p{L}\p{N}'’-]+", "u");

type Word = Vec<u16>;

/// What is left of the gap once the words that carry no other action are gone.
fn actions(gap: &[Word], governed: Governed, relative: bool) -> Vec<&Word> {
    let mut out = Vec::new();
    let mut words = gap.iter().peekable();
    while let Some(word) = words.next() {
        let next = words.peek().map_or(&[][..], |w| w.as_slice());
        // "who does not HAVE a key" has its own verb there, not an auxiliary.
        let owns = relative && test(&HAVE_RE, word) && test(&DETERMINER_RE, next);
        if !owns && (test(&AUXILIARY_RE, word) || test(&PASSED_OVER_RE, word)) {
            continue;
        }
        if governed != Governed::Verb {
            if test(&PREPOSITION_RE, word) {
                continue;
            }
            if test(&DETERMINER_RE, word) {
                words.next();
                continue;
            }
        }
        out.push(word);
    }
    out
}

/// A relative clause is over once its verb has its object.
fn left_the_relative_clause(gap: &[Word], governed: Governed) -> bool {
    gap.iter()
        .position(|w| test(&DETERMINER_RE, w))
        .is_some_and(|object| {
            actions(gap.get(object + 2..).unwrap_or_default(), governed, false)
                .iter()
                .any(|w| !test(&OF_THAN_RE, w))
        })
}

fn governs(
    negator: &[u16],
    prior: &[Word],
    gap: &[Word],
    governed: Governed,
    relative: bool,
) -> bool {
    let Some(last) = gap.last() else { return true };
    // "no two of THE more than 100 levels": the phrase describes a named set.
    if test(&NAMED_SET_RE, last) {
        return false;
    }
    // "do not build OR run": the denial carries to the coordinated verb.
    if let Some(or) = gap.iter().rposition(|w| test(&OR_RE, w)) {
        let allowed = if governed == Governed::Verb { 0 } else { 1 };
        let after = gap.get(or + 1..).unwrap_or_default();
        return or <= 4 && actions(after, governed, false).len() <= allowed;
    }
    if gap.iter().any(|w| test(&CAUSATIVE_RE, w)) {
        return true;
    }
    if governed == Governed::Verb
        && test(&TO_RE, last)
        && gap.iter().any(|w| test(&HANDS_ON_A_TASK_RE, w))
    {
        return true;
    }
    if relative && governed == Governed::Bound && left_the_relative_clause(gap, governed) {
        return false;
    }
    let rest = actions(gap, governed, relative);
    if test(&NO_RE, negator) {
        if governed == Governed::Verb {
            return rest.is_empty();
        }
        let opens_subject = prior.last().is_none_or(|w| test(&BEFORE_A_SUBJECT_RE, w));
        return if opens_subject {
            rest.len() <= 3
        } else {
            gap.len() <= 1
        };
    }
    let first = rest.first().map_or(&[][..], |w| w.as_slice());
    // "without boosters" is a circumstance; "without ever exceeding" is a denial.
    if test(&WITHOUT_RE, negator) && !test(&ING_RE, first) {
        return false;
    }
    match governed {
        Governed::Verb => rest.is_empty(),
        Governed::Method => rest.len() <= 3,
        Governed::Bound => {
            rest.len() <= 1
                || (rest.len() <= if relative { 2 } else { 3 }
                    && test(&TAKES_THE_COUNTED_RE, first))
        }
    }
}

/// `negationBefore`: is the phrase that ends `before` denied?
pub fn negation_before(before: &JsString, governed: Governed) -> Negation {
    let mut plain = replace(&ASIDE_RE, before.units(), "$1 ");
    plain = replace(&ANY_TIME_RE, &plain, " ");
    plain = replace(&NEVER_RE, &plain, "never");
    plain = replace(&AVOID_RE, &plain, "avoid");
    plain = replace(&NOT_ONLY_RE, &plain, " ");
    // A tool's name is one object, whatever it is spelled with.
    plain = replace(&TOOL_NAME_RE, &plain, "it");

    let breaks = SCOPE_BREAK_RE
        .with_borrow_mut(|re| sb_js::jsre::match_all(&plain, re.engine()))
        .unwrap_or_default();
    let mut from = 0;
    let mut relative = false;
    for found in breaks {
        from = found.end;
        relative = test(&RELATIVE_RE, found.as_slice(&plain));
    }
    let mut words: Vec<Word> = split(&WORD_BREAK_RE, plain.get(from..).unwrap_or_default())
        .into_iter()
        .filter(|w| !w.is_empty())
        .collect();
    words.drain(..words.len().saturating_sub(10));
    for (i, word) in words.iter().enumerate().rev() {
        if !test(&NEGATOR_RE, word) {
            continue;
        }
        let gap = words.get(i + 1..).unwrap_or_default();
        let prior = words.get(..i).unwrap_or_default();
        // "that DOES not" is a relative clause; "that THE GAME does not" opens a new subject.
        let own_subject = relative
            && prior
                .iter()
                .all(|w| test(&AUXILIARY_RE, w) || test(&PASSED_OVER_RE, w));
        if governs(word, prior, gap, governed, own_subject) {
            return Negation {
                negated: true,
                adjacent: gap.is_empty(),
            };
        }
    }
    Negation {
        negated: false,
        adjacent: false,
    }
}
