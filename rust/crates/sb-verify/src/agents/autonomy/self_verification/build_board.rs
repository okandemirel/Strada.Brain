//! The process-wide latest build state, published by every verifier.

use std::cell::{Cell, RefCell};

/// What one verifier last published.
#[derive(Clone, Debug)]
pub(super) struct Published {
    pub(super) pending_files: Vec<String>,
    pub(super) has_compilable_changes: bool,
    pub(super) last_build_ok: bool,
    pub(super) at: f64,
}

thread_local! {
    /// A `Map` keyed per verifier instance, in insertion order.
    static BOARD: RefCell<Vec<(u64, Published)>> = const { RefCell::new(Vec::new()) };
    static SEQUENCE: Cell<u64> = const { Cell::new(0) };
}

/// How long a failing publication counts as currently failing.
const FAILING_STATE_STALE_MS: f64 = 10.0 * 60_000.0;

/// The identity of the next verifier.
pub(super) fn next_key() -> u64 {
    SEQUENCE.set(SEQUENCE.get() + 1);
    SEQUENCE.get()
}

pub(super) fn retire(key: u64) {
    BOARD.with_borrow_mut(|board| board.retain(|(k, _)| *k != key));
}

pub(super) fn publish(key: u64, state: Published) {
    BOARD.with_borrow_mut(|board| {
        match board.iter_mut().find(|(k, _)| *k == key) {
            Some((_, held)) => *held = state,
            None => board.push((key, state)),
        }
        // A long-lived daemon runs thousands of verifiers.
        if board.len() > 64 {
            let oldest = board
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| a.1.at.total_cmp(&b.1.at))
                .map(|(i, _)| i);
            if let Some(oldest) = oldest {
                board.remove(oldest);
            }
        }
    });
}

/// The build state [`get_latest_global_build_state`] answers with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GlobalBuildState {
    pub pending_files: Vec<String>,
    pub has_compilable_changes: bool,
    pub last_build_ok: Option<bool>,
}

/// Any currently-failing build wins; otherwise the most recent one.
pub fn get_latest_global_build_state(now_ms: Option<f64>) -> GlobalBuildState {
    let now_ms = now_ms.unwrap_or_else(sb_rt::date_now);
    BOARD.with_borrow(|board| {
        let mut failing: Option<&Published> = None;
        let mut newest: Option<&Published> = None;
        for (_, state) in board {
            let current = now_ms - state.at <= FAILING_STATE_STALE_MS;
            if !state.last_build_ok && current && failing.is_none_or(|f| state.at > f.at) {
                failing = Some(state);
            }
            if newest.is_none_or(|n| state.at > n.at) {
                newest = Some(state);
            }
        }
        failing
            .or(newest)
            .map_or_else(GlobalBuildState::default, |chosen| GlobalBuildState {
                pending_files: chosen.pending_files.clone(),
                has_compilable_changes: chosen.has_compilable_changes,
                last_build_ok: Some(chosen.last_build_ok),
            })
    })
}
