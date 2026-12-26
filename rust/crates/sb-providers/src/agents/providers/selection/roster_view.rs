//! `agents/providers/selection/roster-view.ts`: what an operator sees of model selection. Boot
//! installs the reader.

use std::cell::RefCell;
use std::rc::Rc;

use sb_config::config::model_selection_settings::ModelSelectionMode;
use sb_contracts::AppError;
use sb_js::JsString;

use super::conversation_hold::seat_model_key;
use super::model_verdicts::{ModelRecord, VerdictRecord};
use super::owner_limits::CeilingFrom;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RosterCandidate {
    pub seat: String,
    pub model: String,
    /// "configured" needs no probe; "gone" left the seat's list; else the roster's state.
    pub state: String,
    /// Blended $ per million tokens; `None` is "unknown".
    pub price: Option<f64>,
    /// Why it is not probed, or why the last probe ended as it did.
    pub reason: Option<JsString>,
    pub failed_check: Option<String>,
    pub response_format: Option<bool>,
    pub probed_at: Option<f64>,
    pub next_attempt_at: Option<f64>,
    /// Set while the model is benched and not picked.
    pub benched_until: Option<f64>,
    /// Label and n per kind of work, and pooled; absent when nothing judged it.
    pub kinds: Option<Vec<(String, VerdictRecord)>>,
    pub pooled: Option<VerdictRecord>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RosterSeat {
    pub seat: String,
    pub configured_model: String,
    /// False: the seat's list was never read.
    pub listed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RosterView {
    pub mode: ModelSelectionMode,
    pub price_ceiling: f64,
    pub ceiling_from: CeilingFrom,
    pub probes_per_day: f64,
    pub probes_last_day: f64,
    /// `MODEL_PINS`, as "seat:model".
    pub pins: Vec<String>,
    pub seats: Vec<RosterSeat>,
    pub candidates: Vec<RosterCandidate>,
    pub records: Option<Vec<ModelRecord>>,
}

type Reader = Rc<dyn Fn() -> Result<RosterView, AppError>>;

thread_local! {
    static READER: RefCell<Option<Reader>> = const { RefCell::new(None) };
}

/// The returned function removes the reader unless another has replaced it.
pub fn install_roster_view(read: Reader) -> Box<dyn Fn()> {
    READER.with_borrow_mut(|held| *held = Some(read.clone()));
    Box::new(move || {
        READER.with_borrow_mut(|held| {
            if held.as_ref().is_some_and(|h| Rc::ptr_eq(h, &read)) {
                *held = None;
            }
        });
    })
}

/// What the reader throws reaches the one who asks.
pub fn read_roster_view() -> Result<Option<RosterView>, AppError> {
    READER
        .with_borrow(Clone::clone)
        .map(|read| read())
        .transpose()
}

/// The view an operator reads: each candidate carries its own record.
pub fn with_records(view: RosterView, records: Vec<ModelRecord>) -> RosterView {
    let candidates = view
        .candidates
        .iter()
        .map(|candidate| {
            let key = seat_model_key(&candidate.seat, &candidate.model);
            // A `Map` made of the pairs: the last record of a key wins.
            let record = records
                .iter()
                .rev()
                .find(|r| seat_model_key(&r.seat, &r.model) == key);
            match record {
                Some(record) => RosterCandidate {
                    kinds: Some(record.kinds.clone()),
                    pooled: Some(record.pooled),
                    ..candidate.clone()
                },
                None => candidate.clone(),
            }
        })
        .collect();
    RosterView {
        candidates,
        records: Some(records),
        ..view
    }
}
