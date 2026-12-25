//! `campaign/level-count.ts`: which of a design document's counts is the game's own level count.

use sb_js::JsError;

use crate::re::Pattern;

const ONE_OF: &str = r"(?:level|stage|match|round|run|game|session|puzzle|fight|battle)(?![\w-])";
/// ", and the game ships": another subject, so what follows is not inside "each level".
const NEW_SUBJECT: &str = r"(?:,\s*(?:(?:and|but|while)\s+)?|\b(?:and|but|while)\s+)(?:(?:the|our|this)\s+(?:full\s+)?(?:game|campaign|release)\b|we\b|there\b)";

/// `MINOR_UNIT_RE`: waves and rounds are often parts of a level.
fn minor_unit_re() -> Pattern {
    re!(r"(?:rounds|waves)$", "i")
}

/// `MINOR_UNIT_RE.test(text)`.
pub fn is_minor_unit(text: &[u16]) -> Result<bool, JsError> {
    minor_unit_re().test_u(text)
}

fn holds_parts_source() -> String {
    format!(
        r"\b(?:(?:each|every|per)\s+{ONE_OF}|an?\s+(?:level|stage|match|round|run|session|puzzle|fight|battle)\s+(?:has|is|contains|consists|holds|features|includes|spawns)\b)(?:(?!{NEW_SUBJECT})[^.;])*$"
    )
}

/// Is this figure what one level or match holds?
pub fn counts_what_one_holds(clause_before: &[u16], after: &[u16]) -> Result<bool, JsError> {
    // "5 waves per level".
    let per_one_ahead = re!(
        &format!(r"^\s*(?:per|in\s+(?:each|every|an?))\s+{ONE_OF}"),
        "i"
    );
    Ok(re!(&holds_parts_source(), "i").test_u(clause_before)? || per_one_ahead.test_u(after)?)
}

/// A tutorial's or a demo's size, named before the figure: "the demo includes 2 levels".
pub fn counts_a_subset(clause_before: &[u16], matched: &[u16]) -> Result<bool, JsError> {
    let subset = re!(
        r"\b(?:tutorial|demo|prologue|trial|prototype|vertical\s+slice)\b(?!.*\b(?:and|plus|besides)\b)",
        "i"
    );
    let comma = u16::from(b',');
    let last = clause_before
        .rsplit(|&u| u == comma)
        .next()
        .unwrap_or_default();
    subset.test_u(&[last, matched].concat())
}

/// What `gameLevelCount` reads of a count.
pub trait LevelCount {
    fn value(&self) -> f64;
    fn at(&self) -> usize;
}

/// The one count the delivery is held to: the largest of what the game itself ships, levels,
/// stages or puzzles before waves or rounds. `None` only for no counts at all, where the
/// original's `reduce` throws; no caller passes that.
pub fn game_level_count<'a, T: LevelCount>(
    counts: &'a [T],
    // Values stated for the game itself, not for a tutorial or a demo.
    of_the_game: &[f64],
    // Values counted as something other than waves or rounds.
    whole: &[f64],
) -> Option<&'a T> {
    fn narrow<'a, T: LevelCount>(from: Vec<&'a T>, to: &[f64]) -> Vec<&'a T> {
        let kept: Vec<&T> = from
            .iter()
            .copied()
            .filter(|c| to.contains(&c.value()))
            .collect();
        if kept.is_empty() { from } else { kept }
    }
    narrow(narrow(counts.iter().collect(), of_the_game), whole)
        .into_iter()
        .reduce(|max, c| {
            if c.value() > max.value() || (c.value() == max.value() && c.at() < max.at()) {
                c
            } else {
                max
            }
        })
}
