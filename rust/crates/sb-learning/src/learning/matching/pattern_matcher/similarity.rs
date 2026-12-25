//! The similarity algorithms: bounded edit distance, token cosine, the trigger named in a
//! request, and their blend. Lengths are UTF-16 units.

use std::cell::RefCell;
use std::collections::HashSet;

use sb_js::JsString;

use crate::text::{is_space, lower};

/// The longest prefix of either string an edit distance is computed over.
pub const MAX_EDIT_DISTANCE_CHARS: usize = 512;

/// Slack for floating-point thresholds, so a score exactly on a bar is kept.
const THRESHOLD_EPSILON: f64 = 1e-9;

/// The Levenshtein distance, or `max_distance + 1` as soon as it is known to exceed
/// `max_distance`.
pub fn bounded_levenshtein(a: &JsString, b: &JsString, max_distance: f64) -> f64 {
    levenshtein(a.units(), b.units(), max_distance)
}

fn levenshtein(a: &[u16], b: &[u16], max_distance: f64) -> f64 {
    // Rows run over `b`, columns over the shorter `a`.
    let (a, b) = if a.len() > b.len() { (b, a) } else { (a, b) };
    let n = a.len();
    let m = b.len();
    if max_distance.is_nan() {
        // Every cell is then 0 and no row is filled.
        return if n == 0 { m as f64 } else { 0.0 };
    }
    let limit = max_distance.floor().min(m as f64).max(0.0) as i64;
    let over = limit + 1;
    let (n, m) = (n as i64, m as i64);
    if m - n > limit {
        return over as f64;
    }
    if n == 0 {
        return m as f64;
    }

    let width = n as usize + 1;
    let mut prev: Vec<i64> = (0..=n).map(|j| if j <= limit { j } else { over }).collect();
    let mut curr: Vec<i64> = vec![0; width];
    let at = |row: &[i64], j: i64| row.get(j as usize).copied().unwrap_or(over);
    let set = |row: &mut [i64], j: i64, v: i64| {
        if let Some(cell) = row.get_mut(j as usize) {
            *cell = v;
        }
    };

    for i in 1..=m {
        let lo = (i - limit).max(1);
        let hi = (i + limit).min(n);
        // Cells left of the band can only hold distances above the limit.
        let first = if lo == 1 && i <= limit { i } else { over };
        set(&mut curr, lo - 1, first);
        let mut row_min = first;
        let code = b.get(i as usize - 1).copied();
        for j in lo..=hi {
            let substitution = at(&prev, j - 1) + i64::from(a.get(j as usize - 1).copied() != code);
            let v = substitution.min(at(&prev, j) + 1).min(at(&curr, j - 1) + 1);
            set(&mut curr, j, v.min(over));
            row_min = row_min.min(v);
        }
        if hi < n {
            set(&mut curr, hi + 1, over);
        }
        // Every later row is at least this row's minimum.
        if row_min > limit {
            return over as f64;
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    let last = at(&prev, n);
    (if last > limit { over } else { last }) as f64
}

/// Normalised edit-distance similarity: exact whenever it is at least `min_similarity`, and 0
/// below that.
pub fn string_similarity(a: &JsString, b: &JsString, min_similarity: f64) -> f64 {
    if a == b {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let ceiling = a.len().min(b.len()) as f64 / a.len().max(b.len()) as f64;
    if ceiling + THRESHOLD_EPSILON < min_similarity {
        return 0.0;
    }
    let cut = |s: &'_ [u16]| s.len().min(MAX_EDIT_DISTANCE_CHARS);
    let x = a.units().get(..cut(a.units())).unwrap_or_default();
    let y = b.units().get(..cut(b.units())).unwrap_or_default();
    let max_length = x.len().max(y.len()) as f64;
    // `Math.max` keeps NaN.
    let room = 1.0 - min_similarity;
    let room = if room.is_nan() { room } else { room.max(0.0) };
    let max_distance = (room * max_length + THRESHOLD_EPSILON).floor();
    let distance = levenshtein(x, y, max_distance);
    if distance > max_distance {
        return 0.0;
    }
    let score = 1.0 - distance / max_length;
    ceiling.min(score)
}

/// `new Set(text.toLowerCase().split(/\s+/))`: a leading or trailing space leaves an empty
/// token.
pub(super) fn token_set(text: &JsString) -> HashSet<Vec<u16>> {
    let lower = lower(text);
    let mut tokens = HashSet::new();
    let mut current: Vec<u16> = Vec::new();
    let mut in_space = false;
    for &unit in lower.units() {
        if is_space(unit) {
            if !in_space {
                tokens.insert(std::mem::take(&mut current));
            }
            in_space = true;
        } else {
            current.push(unit);
            in_space = false;
        }
    }
    tokens.insert(current);
    tokens
}

/// Cosine similarity of two token sets.
pub(super) fn token_cosine(a: &HashSet<Vec<u16>>, b: &HashSet<Vec<u16>>) -> f64 {
    let (small, large) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    let shared = small.iter().filter(|t| large.contains(*t)).count();
    let score = shared as f64 / ((a.len() * b.len()) as f64).sqrt();
    if score.is_nan() { 0.0 } else { score }
}

thread_local! {
    static NOT_WORD: RefCell<Option<sb_js::Regex>> =
        RefCell::new(sb_js::Regex::new(r"[^\p{L}\p{N}]+", "u").ok());
}

/// Lower-cased runs of letters and digits.
fn words(text: &JsString) -> Vec<String> {
    // A lone surrogate is neither: it separates, as the replacement character does.
    let lower = lower(text).to_string_lossy();
    NOT_WORD.with_borrow(|re| {
        re.as_ref()
            .and_then(|re| re.split(&lower).ok())
            .unwrap_or_default()
            .into_iter()
            .flatten()
            .filter(|word| !word.is_empty())
            .collect()
    })
}

/// A request's words joined so a phrase can be looked up in it whole-word.
pub(super) fn phrase_index(text: &JsString) -> String {
    format!(" {} ", words(text).join(" "))
}

/// The fewest words a trigger needs before finding it in a request counts.
const MIN_TRIGGER_PHRASE_WORDS: usize = 2;

/// What a trigger found whole inside a request scores.
pub(super) const TRIGGER_IN_REQUEST_SIMILARITY: f64 = 0.8;

/// Whether the request holds the trigger's words, in order, as a phrase.
pub(super) fn request_names_trigger(request_index: &str, trigger: &JsString) -> bool {
    let trigger_words = words(trigger);
    trigger_words.len() >= MIN_TRIGGER_PHRASE_WORDS
        && request_index.contains(&format!(" {} ", trigger_words.join(" ")))
}

/// The fuzzy score a 0.6·fuzzy + 0.4·cosine blend needs to reach `min_score`.
pub(super) fn fuzzy_floor_for(min_score: f64, cosine: f64) -> f64 {
    let floor = (min_score - cosine * 0.4) / 0.6 - THRESHOLD_EPSILON;
    if floor.is_nan() {
        floor
    } else {
        floor.max(0.0)
    }
}

/// The lexical similarity the dedup decision uses: exact whenever it is at least `min_score`.
pub fn combined_similarity(a: &JsString, b: &JsString, min_score: f64) -> f64 {
    if a == b {
        return 1.0;
    }
    let cosine = token_cosine(&token_set(a), &token_set(b));
    let floor = fuzzy_floor_for(min_score, cosine);
    let fuzzy = if floor > 1.0 {
        0.0
    } else {
        string_similarity(a, b, floor)
    };
    fuzzy * 0.6 + cosine * 0.4
}
