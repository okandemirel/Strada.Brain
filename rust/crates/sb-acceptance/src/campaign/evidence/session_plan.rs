//! Which sessions one run plays (`campaign/producer-evidence.ts`).

use sb_js::number::{number_to_string, to_number};
use sb_js::{to_lower_case, trim};

use super::types::{MAX_SESSIONS_PER_RUN, PLAY_RUN_BUDGET_MS, RequestedSessions};

/// How many sessions of this length fit one run's budget; zero when none does.
pub fn sessions_that_fit_one_run(
    deadline_seconds: f64,
    boot_seconds: f64,
    budget_ms: Option<f64>,
) -> f64 {
    let budget_ms = budget_ms.unwrap_or(PLAY_RUN_BUDGET_MS);
    let per_session = (deadline_seconds + 5.0) * 1000.0;
    let overhead = (boot_seconds + 15.0) * 1000.0 + 30_000.0;
    let fit = ((budget_ms - overhead) / per_session).floor();
    // `Math.max(0, fit)`: NaN stays NaN and -0 becomes 0.
    if fit.is_nan() || fit > 0.0 { fit } else { 0.0 }
}

fn integer(n: f64) -> bool {
    n.is_finite() && n.fract() == 0.0
}

/// The next sessions nobody has played yet, as a spec the runner understands.
pub fn next_session_batch(
    catalogue: f64,
    already_played: &[f64],
    batch_size: f64,
) -> Option<String> {
    // A NaN batch size gives a NaN cap, below which no length is.
    if !integer(catalogue) || catalogue < 1.0 || batch_size.is_nan() {
        return None;
    }
    let size = batch_size.floor().min(MAX_SESSIONS_PER_RUN).max(1.0);
    let mut next: Vec<f64> = Vec::new();
    let mut index = 1.0;
    while index <= catalogue && (next.len() as f64) < size {
        if !already_played.contains(&index) {
            next.push(index);
        }
        index += 1.0;
    }
    let (first, last) = (*next.first()?, *next.last()?);
    let contiguous = next
        .windows(2)
        .all(|w| matches!(w, [a, b] if *b == a + 1.0));
    Some(if contiguous && next.len() > 1 {
        format!("{}-{}", number_to_string(first), number_to_string(last))
    } else {
        let parts: Vec<String> = next.iter().map(|&n| number_to_string(n)).collect();
        parts.join(",")
    })
}

/// Which sessions a play-through was asked for, read from the spec the producer receives.
pub fn sessions_requested(spec: Option<&str>) -> RequestedSessions {
    let text = spec.map_or_else(String::new, |s| to_lower_case(trim(s)));
    if text.is_empty() {
        return RequestedSessions::List(vec![1.0]);
    }
    if text == "all" {
        return RequestedSessions::All;
    }
    let mut out: Vec<f64> = Vec::new();
    let room = |out: &[f64]| (out.len() as f64) < MAX_SESSIONS_PER_RUN;
    for part in text.split(',') {
        let range: Vec<&str> = trim(part).split('-').collect();
        let a = range.first().map_or(f64::NAN, |v| to_number(v));
        let b = match range.as_slice() {
            [_, b] => Some(to_number(b)),
            _ => None,
        };
        match b {
            Some(b) if integer(a) && integer(b) => {
                let mut i = a;
                while i <= b && room(&out) {
                    if i >= 1.0 {
                        out.push(i);
                    }
                    i += 1.0;
                }
            }
            _ if integer(a) && a >= 1.0 && room(&out) => out.push(a),
            _ => {}
        }
    }
    // An unreadable spec asks for the session the runner falls back to.
    if out.is_empty() {
        out.push(1.0);
    }
    RequestedSessions::List(out)
}
