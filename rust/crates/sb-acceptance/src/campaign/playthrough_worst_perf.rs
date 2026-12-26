//! `campaign/playthrough-worst-perf.ts`.

use super::types::{PlaythroughEvidence, PlaythroughPerf, PlaythroughSession};

/// `Math.min(...values)`, or nothing for none.
fn min(values: impl Iterator<Item = f64>) -> Option<f64> {
    values.fold(None, |least: Option<f64>, v| {
        Some(match least {
            None => v,
            Some(least) if least.is_nan() || v.is_nan() => f64::NAN,
            Some(least) if v < least || (v == least && v.is_sign_negative()) => v,
            Some(least) => least,
        })
    })
}

/// `Math.max(...values)`, or nothing for none.
fn max(values: impl Iterator<Item = f64>) -> Option<f64> {
    values.fold(None, |most: Option<f64>, v| {
        Some(match most {
            None => v,
            Some(most) if most.is_nan() || v.is_nan() => f64::NAN,
            Some(most) if v > most || (v == most && most.is_sign_negative()) => v,
            Some(most) => most,
        })
    })
}

/// The last round's verdict, with the timing of the worst round across all of them.
pub fn with_worst_perf(
    last: &PlaythroughEvidence,
    rounds: &[PlaythroughEvidence],
) -> PlaythroughEvidence {
    let perfs: Vec<&PlaythroughPerf> = rounds.iter().filter_map(|r| r.perf.as_ref()).collect();
    let Some(last_perf) = last.perf.as_ref().filter(|_| !perfs.is_empty()) else {
        return last.clone();
    };
    let avg_fps = min(perfs.iter().filter_map(|p| p.avg_fps));
    let worst_frame_ms = max(perfs.iter().filter_map(|p| p.worst_frame_ms));
    let boot_seconds = max(perfs.iter().filter_map(|p| p.boot_seconds));
    // Every round's sessions, each with its own clock: a later round's answers for its index.
    let mut by_index: Vec<(f64, PlaythroughSession)> = Vec::new();
    for round in rounds {
        for session in round.sessions.iter().flatten() {
            let Some(index) = session.index else {
                continue;
            };
            let same = |k: f64| k == index || (k.is_nan() && index.is_nan());
            match by_index.iter_mut().find(|(k, _)| same(*k)) {
                Some((_, kept)) => *kept = session.clone(),
                None => by_index.push((index, session.clone())),
            }
        }
    }
    by_index.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut out = last.clone();
    if !by_index.is_empty() {
        out.sessions = Some(by_index.into_iter().map(|(_, s)| s).collect());
    }
    out.perf = Some(PlaythroughPerf {
        medium: last_perf.medium.clone(),
        boot_seconds: boot_seconds.or(last_perf.boot_seconds),
        play_seconds: max(perfs.iter().map(|p| p.play_seconds)).unwrap_or(f64::NEG_INFINITY),
        play_frames: max(perfs.iter().map(|p| p.play_frames)).unwrap_or(f64::NEG_INFINITY),
        avg_fps: avg_fps.or(last_perf.avg_fps),
        worst_frame_ms: worst_frame_ms.or(last_perf.worst_frame_ms),
    });
    out
}
