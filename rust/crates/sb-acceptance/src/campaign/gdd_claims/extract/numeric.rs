//! Every numeric claim in a design document that this module knows how to read.

use std::collections::HashMap;

use sb_js::jsre::Match;
use sb_js::number::{number_to_string, to_number};
use sb_js::{JsError, JsString};

use super::super::clause::{clause_tail, fragment, platform_of_claim, to_seconds};
use super::super::{ClaimKind, Comparator, NumericClaim, cut, is_mandatory_floor, units};
use crate::campaign::comparison_reader::{Bound, BoundSide, read_bound};
use crate::campaign::level_count::{
    LevelCount, counts_a_subset, counts_what_one_holds, game_level_count, is_minor_unit,
};
use crate::re::Pattern;

const MAX_CLAIMS: usize = 12;

/// One figure or a range ("30-60", "between 30 and 60"); never the fraction of "59.94".
fn fps_re() -> Pattern {
    re!(
        r"(?<![\w]|\d[.,])(\d{2,3}(?:[.,]\d+)?)(?:(?:\s*(?:[-–—~]|to\b|ile\b)\s*|(?<=\bbetween\s+[\d.,]+)\s+and\s+)(\d{2,3}(?:[.,]\d+)?))?\s*(?:fps|frames?\s+per\s+second)\b",
        "dgi"
    )
}

/// A count with its separators and an optional "+": "20 levels", "6,250+ levels".
fn level_count_re() -> Pattern {
    re!(
        r"\b(\d{1,3}(?:[.,]\d{3})+|\d{1,5})\s*(\+|\s+or\s+(?:more|fewer|less))?\s+((?:(?!(?:of|per|in|for|across|with|and|to|from|between|by|over|after|before|than|each|about|up|complete[sd]?|completing|play(?:s|ed|ing)?|finish(?:es|ed|ing)?|unlock(?:s|ed|ing)?|clear(?:s|ed|ing)?|beat(?:s|en|ing)?|reach(?:es|ed|ing)?|attempt(?:s|ed|ing)?|skip(?:s|ped|ping)?)\b)[a-z][a-z-]{2,14}\s+){0,3})(?:levels|stages|rounds|puzzles|worlds|chapters|waves)\b",
        "gi"
    )
}

fn session_re() -> Pattern {
    re!(
        r"\b(?:each|every|per|a|one|single|average|typical)\s+(?:level|session|round|match|run|game|play\s+session|attempt)\b[^.\n]{0,50}?\b(\d+(?:\.\d+)?)(?:\s*(?:[-–~]|to)\s*(\d+(?:\.\d+)?))?\s*(ms|s|secs?|seconds?|min(?:ute)?s?)\b",
        "dgi"
    )
}

/// The bound the words around a figure put on it, read within its clause.
fn bound_at(text: &[u16], at: usize, end: usize) -> Result<Option<Bound>, JsError> {
    read_bound(
        clause_tail(cut(text, at.saturating_sub(60), at)),
        cut(text, end, end + 60),
    )
}

fn comparator_of(side: BoundSide) -> Option<Comparator> {
    match side {
        BoundSide::Min => Some(Comparator::Min),
        BoundSide::Max => Some(Comparator::Max),
        BoundSide::Eq => Some(Comparator::Eq),
        BoundSide::Unclear => None,
    }
}

fn number(digits: &[u16]) -> f64 {
    to_number(&String::from_utf16_lossy(digits))
}

/// A number written with thousands separators: "4,500" and "4.500" are 4500.
fn count_value(digits: &[u16]) -> f64 {
    let kept: Vec<u16> = digits
        .iter()
        .copied()
        .filter(|&u| u != u16::from(b'.') && u != u16::from(b','))
        .collect();
    number(&kept)
}

/// WHICH WAY the document's count points; `None` when it cannot be told. A STRICT bound on a whole
/// number is a bound on the next one.
fn count_bound(
    text: &[u16],
    at: usize,
    digits: &[u16],
    matched: &[u16],
    qualifier: &[u16],
) -> Result<Option<(Comparator, f64)>, JsError> {
    let value = count_value(digits);
    // "6,250+ levels"; and "12 levels or fewer", where the words follow the noun.
    if qualifier.contains(&u16::from(b'+')) {
        return Ok(Some((Comparator::Min, value)));
    }
    let bound = match bound_at(text, at, at + digits.len())? {
        Some(bound) => Some(bound),
        None => bound_at(text, at, at + matched.len())?,
    };
    let Some(bound) = bound else {
        return Ok(Some((Comparator::Eq, value)));
    };
    let Some(comparator) = comparator_of(bound.side) else {
        return Ok(None);
    };
    if !bound.strict {
        return Ok(Some((comparator, value)));
    }
    Ok(Some((
        comparator,
        if bound.side == BoundSide::Min {
            value + 1.0
        } else {
            (value - 1.0).max(0.0)
        },
    )))
}

#[derive(Clone)]
struct Found {
    claim: NumericClaim,
    at: usize,
}

impl LevelCount for Found {
    fn value(&self) -> f64 {
        self.claim.value
    }
    fn at(&self) -> usize {
        self.at
    }
}

#[derive(Default)]
struct Claims {
    found: Vec<Found>,
    /// Kind, comparator, value and platforms, to the claim's place in `found`.
    seen: HashMap<(&'static str, &'static str, String, String), usize>,
}

impl Claims {
    fn push(&mut self, claim: NumericClaim, at: usize) -> Result<(), JsError> {
        // …AND THE PLATFORM ITS CLAUSE NAMES: equal numbers on different platforms are different
        // requirements.
        let targets = platform_of_claim(claim.text.units())?
            .map(|p| {
                p.targets
                    .iter()
                    .map(|t| t.as_str())
                    .collect::<Vec<_>>()
                    .join("/")
            })
            .unwrap_or_default();
        let key = (
            claim.kind.as_str(),
            claim.comparator.as_str(),
            number_to_string(claim.value),
            targets,
        );
        let existing = self.seen.get(&key).copied();
        let Some(already) = existing.and_then(|i| self.found.get_mut(i)) else {
            self.seen.insert(key, self.found.len());
            self.found.push(Found { claim, at });
            return Ok(());
        };
        // The same requirement written twice keeps its EARLIEST position; a MANDATORY phrasing
        // wins over a soft one, whichever came first.
        let take_text = is_mandatory_floor(claim.text.units())?
            && !is_mandatory_floor(already.claim.text.units())?;
        if at < already.at || take_text {
            let text = if take_text {
                claim.text.clone()
            } else {
                already.claim.text.clone()
            };
            *already = Found {
                at: at.min(already.at),
                claim: NumericClaim { text, ..claim },
            };
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct NumericClaims {
    pub claims: Vec<NumericClaim>,
    pub truncated: usize,
    /// The other level counts the document names, largest first.
    pub other_level_counts: Vec<f64>,
}

fn group<'a>(text: &'a [u16], m: &Match, i: usize) -> &'a [u16] {
    m.group(text, i).unwrap_or_default()
}

fn claim(
    kind: ClaimKind,
    comparator: Comparator,
    value: f64,
    text: &[u16],
    m: &Match,
) -> Result<NumericClaim, JsError> {
    Ok(NumericClaim {
        kind,
        comparator,
        value,
        text: fragment(text, m.index, m.end - m.index)?,
    })
}

fn frame_rates(text: &[u16], claims: &mut Claims) -> Result<(), JsError> {
    for m in fps_re().all_u(text)? {
        let mut figures: Vec<(usize, usize)> = [m.get(1), m.get(2)].into_iter().flatten().collect();
        // "Stage 12 - 60 fps": the first number names something and starts no range.
        let names_a_part = re!(
            r"\b(?:level|stage|world|chapter|phase|zone|act|iphone|ipad|ios|android|windows|mac(?:os)?|pixel|galaxy|gen|version|series|model)s?\s*$",
            "i"
        );
        if figures.len() == 2
            && names_a_part.test_u(cut(text, m.index.saturating_sub(16), m.index))?
        {
            figures.remove(0);
        }
        let (Some(&(first, _)), Some(&(_, last))) = (figures.first(), figures.last()) else {
            continue;
        };
        // A frame-rate figure is a FLOOR unless the document says otherwise. A range's floor is
        // its lower end, its cap the upper one.
        let side = bound_at(text, first, last)?.map(|b| b.side);
        if side == Some(BoundSide::Unclear) {
            continue;
        }
        let capped = side == Some(BoundSide::Max);
        let stated = figures.iter().map(|&(from, to)| {
            number(
                &cut(text, from, to)
                    .iter()
                    .map(|&u| {
                        if u == u16::from(b',') {
                            u16::from(b'.')
                        } else {
                            u
                        }
                    })
                    .collect::<Vec<_>>(),
            )
        });
        let value = if capped {
            stated.fold(f64::NEG_INFINITY, f64::max)
        } else {
            stated.fold(f64::INFINITY, f64::min)
        };
        if !(10.0..=240.0).contains(&value) {
            continue;
        }
        let comparator = if capped {
            Comparator::Max
        } else {
            Comparator::Min
        };
        claims.push(claim(ClaimKind::Fps, comparator, value, text, &m)?, m.index)?;
    }
    Ok(())
}

fn boot_times(text: &[u16], claims: &mut Claims) -> Result<(), JsError> {
    let boot = re!(
        r"\b(?:load(?:ing|s)?|boot(?:s|ing)?|start-?up|launch(?:es|ing)?|cold\s+start|time\s+to\s+(?:play|interactive|first\s+frame))\b[^.;\n]{0,60}?(?:\b(?:under|below|within|less\s+than|no\s+more\s+than|at\s+most|max(?:imum)?(?:\s+of)?)\b|<=?|≤)\s*(\d+(?:\.\d+)?)\s*(ms|milliseconds?|s|secs?|seconds?|min(?:ute)?s?)\b",
        "gi"
    );
    let boot_reversed = re!(
        r"\b(?:under|below|within|less\s+than|no\s+more\s+than|at\s+most)\s*(\d+(?:\.\d+)?)\s*(ms|milliseconds?|s|secs?|seconds?|min(?:ute)?s?)\b[^.;\n]{0,40}?\b(?:to\s+)?(?:load(?:ing)?|boot(?:ing)?|start-?up|launch|first\s+frame|interactive)\b",
        "gi"
    );
    // The subject of the timing is a LEVEL opening, not the application starting.
    let loads_a_level = re!(
        r"\b(?:level|stage|scene|round|puzzle|match|map)s?\b[^.\n]{0,12}?\b(?:load|open|enter|ready|transition)|\b(?:load|open|enter)(?:s|ing)?\b[^.\n]{0,12}?\b(?:level|stage|scene|round|puzzle|match|map)s?\b",
        "i"
    );
    for re in [boot, boot_reversed] {
        for m in re.all_u(text)? {
            let value = to_seconds(number(group(text, &m, 1)), group(text, &m, 2));
            if value <= 0.0 || value > 600.0 {
                continue;
            }
            // A LEVEL LOAD IS NOT A COLD BOOT. Read WITHIN THE CLAUSE.
            let at = m.index;
            let mut subject = clause_tail(cut(text, at.saturating_sub(20), at)).to_vec();
            subject.extend_from_slice(m.as_slice(text));
            let kind = if loads_a_level.test_u(&subject)? {
                ClaimKind::LevelLoadSeconds
            } else {
                ClaimKind::BootSeconds
            };
            claims.push(claim(kind, Comparator::Max, value, text, &m)?, at)?;
        }
    }
    Ok(())
}

/// The level counts, and which of their values are the game's own and whole levels.
fn level_counts(
    text: &[u16],
    claims: &mut Claims,
    whole_counts: &mut Vec<f64>,
    game_counts: &mut Vec<f64>,
) -> Result<(), JsError> {
    // "2 worlds with 12 levels each" is 24 levels. The spans the multiplication consumed are not
    // read again below.
    let multiply = re!(
        r"\b(\d{1,3})\s+(?:worlds|chapters|acts|episodes|zones)\b[^.\n]{0,20}?\b(?:each\s+(?:with|holding|containing|of)|with|of|holding|containing)\s+(\d{1,3})\s+(?:levels|stages|rounds|puzzles|waves)(?:\s+(?:each|per\s+\w+|apiece))?\b",
        "gi"
    );
    let mut multiplied: Vec<(usize, usize)> = Vec::new();
    for m in multiply.all_u(text)? {
        let outer = number(group(text, &m, 1));
        let inner = number(group(text, &m, 2));
        let total = outer * inner;
        let matched = m.as_slice(text);
        // "each"/"per"/"apiece" means PER container; "in total" means the inner number IS the total.
        let distributive = re!(r"\b(?:each|per\s+\w+|apiece)\b", "i").test_u(matched)?
            && !re!(r"\bin total\b", "i").test_u(matched)?;
        if distributive && outer >= 1.0 && inner >= 1.0 && total <= 999.0 {
            multiplied.push((m.index, m.end));
            let head = re!(r"\s+(?:each|apiece|per\s+\w+)$", "i").replace_u(matched, "")?;
            if !is_minor_unit(&head)? {
                whole_counts.push(total);
            }
            game_counts.push(total);
            claims.push(
                claim(ClaimKind::LevelCount, Comparator::Eq, total, text, &m)?,
                m.index,
            )?;
        }
    }
    let container = re!(r"\b(?:worlds|chapters|acts|episodes|zones)\b", "i");
    let level_word_ahead = re!(r"\b\d{1,3}\s+(?:levels|stages|rounds|puzzles|waves)\b", "i");
    // A count of levels PLAYED is not a count of levels SHIPPED.
    let plays_not_ships = re!(
        r"\b(?:complete[sd]?|completing|finish(?:es|ed|ing)?|play(?:s|ed|ing)?|clear(?:s|ed|ing)?|beat(?:s|en|ing)?|reach(?:es|ed|ing)?|unlock(?:s|ed|ing)?|attempt(?:s|ed|ing)?|replay(?:s|ed|ing)?)\s+$",
        "i"
    );
    // "90 second rounds" times a round; it counts nothing.
    let timed_filler = re!(
        r"(?<![a-z])(?:milliseconds?|seconds?|secs?|minutes?|mins?|hours?)(?![a-z])",
        "i"
    );
    for m in level_count_re().all_u(text)? {
        let at = m.index;
        if multiplied.iter().any(|&(from, to)| at >= from && at < to) {
            continue;
        }
        let matched = m.as_slice(text);
        // The CONTAINER count is not a level count when the sentence goes on to give one.
        if container.test_u(matched)? && level_word_ahead.test_u(cut(text, m.end, m.end + 40))? {
            continue;
        }
        let before = clause_tail(cut(text, at.saturating_sub(24), at));
        if plays_not_ships.test_u(before)? {
            continue;
        }
        if timed_filler.test_u(group(text, &m, 3))? {
            continue;
        }
        let part_noun = !re!(r"levels$", "i").test_u(matched)?;
        let clause = clause_tail(cut(text, at.saturating_sub(80), at));
        if part_noun && counts_what_one_holds(clause, cut(text, m.end, m.end + 30))? {
            continue;
        }
        let bound = count_bound(text, at, group(text, &m, 1), matched, group(text, &m, 2))?;
        if let Some((comparator, value)) = bound
            && (1.0..=100_000.0).contains(&value)
        {
            let subset = counts_a_subset(clause, matched)?;
            if !subset {
                game_counts.push(value);
            }
            if !subset && !is_minor_unit(matched)? {
                whole_counts.push(value);
            }
            claims.push(
                claim(ClaimKind::LevelCount, comparator, value, text, &m)?,
                at,
            )?;
        }
    }
    Ok(())
}

fn session_lengths(text: &[u16], claims: &mut Claims) -> Result<(), JsError> {
    for m in session_re().all_u(text)? {
        let unit = m.group(text, 3).map_or_else(|| units("s"), <[u16]>::to_vec);
        let ranged = m.group(text, 2);
        let upper = to_seconds(number(ranged.unwrap_or_else(|| group(text, &m, 1))), &unit);
        // WHICH WAY, read from the words next to the figure. A range still carries both bounds.
        let (figure_at, figure_end) = m.get(1).unwrap_or((m.index, m.index));
        let side = match ranged {
            None => bound_at(text, figure_at, figure_end)?.map(|b| b.side),
            Some(_) => None,
        };
        if side == Some(BoundSide::Unclear) {
            continue;
        }
        // "EXACTLY 30 seconds", or "always lasts 30 s", is neither a floor nor a ceiling.
        let clause = clause_tail(cut(text, m.index.saturating_sub(10), figure_at));
        let exactly =
            ranged.is_none() && re!(r"\b(?:exactly|precisely|always)\b\D*$", "i").test_u(clause)?;
        let comparator = side.and_then(comparator_of).unwrap_or(if exactly {
            Comparator::Eq
        } else {
            Comparator::Max
        });
        if upper > 0.0 && upper <= 4.0 * 3600.0 {
            claims.push(
                claim(ClaimKind::SessionSeconds, comparator, upper, text, &m)?,
                m.index,
            )?;
        }
        // "a round lasts 30–60 seconds" has a FLOOR as well.
        if ranged.is_some() {
            let lower = to_seconds(number(group(text, &m, 1)), &unit);
            if lower > 0.0 && lower < upper {
                claims.push(
                    claim(ClaimKind::SessionSeconds, Comparator::Min, lower, text, &m)?,
                    m.index,
                )?;
            }
        }
    }
    Ok(())
}

/// Every numeric claim in the GDD this module knows how to read, in document order, de-duplicated
/// by kind and value, capped at twelve (the cap is reported through `truncated`).
pub fn extract_numeric_claims(gdd_text: impl Into<JsString>) -> Result<NumericClaims, JsError> {
    let text = gdd_text.into().into_units();
    let mut claims = Claims::default();
    frame_rates(&text, &mut claims)?;
    boot_times(&text, &mut claims)?;
    let mut whole_counts = Vec::new();
    let mut game_counts = Vec::new();
    level_counts(&text, &mut claims, &mut whole_counts, &mut game_counts)?;
    session_lengths(&text, &mut claims)?;
    let mut found = claims.found;
    // ONE LEVEL COUNT: every level_count claim is measured against the same session catalog.
    let is_count = |f: &Found| f.claim.kind == ClaimKind::LevelCount;
    let level_counts: Vec<Found> = found.iter().filter(|f| is_count(f)).cloned().collect();
    let mut other_level_counts = Vec::new();
    if level_counts.len() > 1
        && let Some(biggest) = game_level_count(&level_counts, &game_counts, &whole_counts)
    {
        let biggest = level_counts
            .iter()
            .position(|c| std::ptr::eq(c, biggest))
            .unwrap_or(0);
        // NOT SILENTLY DROPPED: the others are carried so the report can name them.
        let mut nth = 0;
        found.retain(|f| {
            if !is_count(f) {
                return true;
            }
            let keep = nth == biggest;
            nth += 1;
            if !keep {
                other_level_counts.push(f.claim.value);
            }
            keep
        });
    }
    other_level_counts.sort_by(|a: &f64, b: &f64| b.total_cmp(a));
    // DOCUMENT ORDER, then the cap.
    found.sort_by_key(|f| f.at);
    let truncated = found.len().saturating_sub(MAX_CLAIMS);
    found.truncate(MAX_CLAIMS);
    Ok(NumericClaims {
        claims: found.into_iter().map(|f| f.claim).collect(),
        truncated,
        other_level_counts,
    })
}
