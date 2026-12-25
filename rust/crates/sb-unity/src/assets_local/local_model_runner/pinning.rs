//! Pinning weights that were downloaded before the weights lock existed.

use std::cell::RefCell;
use std::collections::HashSet;

use sb_js::{JsString, date};
use sb_log::get_logger_safe;

use super::hf_cache::{Snapshot, downloaded_snapshot};
use super::layout;
use crate::assets_local::model_catalog::{LOCAL_MODEL_CATALOG, LocalModelSpec};
use crate::assets_local::weights_lock::{
    WEIGHTS_LOCK_FILE, WeightsPin, WeightsPinOrigin, has_entry, read_weights_lock,
    record_weights_pin,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdoptionOutcome {
    Adopted,
    AlreadyPinned,
    CatalogRevision,
    NotDownloaded,
    Ambiguous,
    Incomplete,
    LockUnreadable,
    WriteFailed,
}

impl AdoptionOutcome {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Adopted => "adopted",
            Self::AlreadyPinned => "already-pinned",
            Self::CatalogRevision => "catalog-revision",
            Self::NotDownloaded => "not-downloaded",
            Self::Ambiguous => "ambiguous",
            Self::Incomplete => "incomplete",
            Self::LockUnreadable => "lock-unreadable",
            Self::WriteFailed => "write-failed",
        }
    }
}

/// What adoption did for one catalog model; only `Adopted` wrote anything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WeightsAdoption {
    pub model_id: String,
    pub outcome: AdoptionOutcome,
    pub revision: Option<String>,
    pub detail: Option<String>,
}

fn warn(message: String) {
    let _ = get_logger_safe().warn(message.as_str(), None);
}

/// `new Date().toISOString()`.
pub(super) fn now_iso() -> String {
    date::to_iso_string(sb_rt::date_now()).unwrap_or_default()
}

/// Pins weights cached before the lock existed, from the HF cache on disk, with no network and
/// no hashing: refs/main when its snapshot passes the readiness check, else the one snapshot
/// that does. A model with a catalog revision or any lock entry is never touched, and an
/// unreadable lock is not written to.
#[must_use]
pub fn adopt_downloaded_weights(catalog: &[LocalModelSpec]) -> Vec<WeightsAdoption> {
    let lock_path = layout::weights_lock();
    let made = |spec: &LocalModelSpec, outcome, detail: Option<String>| WeightsAdoption {
        model_id: spec.id.clone(),
        outcome,
        revision: None,
        detail,
    };
    let pins = match read_weights_lock(&lock_path) {
        Ok(pins) => pins,
        Err(detail) => {
            warn(format!(
                "assets-local: cached weights were not checked for pinning: {detail}"
            ));
            return catalog
                .iter()
                .map(|spec| made(spec, AdoptionOutcome::LockUnreadable, Some(detail.clone())))
                .collect();
        }
    };
    catalog
        .iter()
        .map(|spec| {
            if spec.weights_revision.is_some() {
                return made(spec, AdoptionOutcome::CatalogRevision, None);
            }
            if has_entry(&pins, &spec.id) {
                return made(spec, AdoptionOutcome::AlreadyPinned, None);
            }
            let unpinned = |outcome, detail: String| {
                warn(format!(
                    "assets-local: {} weights stay unpinned until they are next downloaded: \
                     {detail}",
                    spec.id
                ));
                made(spec, outcome, Some(detail))
            };
            let (revision, detail) = match downloaded_snapshot(spec) {
                Snapshot::Adopted { revision, detail } => (revision, detail),
                Snapshot::NotDownloaded(detail) => {
                    return made(spec, AdoptionOutcome::NotDownloaded, Some(detail));
                }
                Snapshot::Ambiguous(detail) => {
                    return unpinned(AdoptionOutcome::Ambiguous, detail);
                }
                Snapshot::Incomplete(detail) => {
                    return unpinned(AdoptionOutcome::Incomplete, detail);
                }
            };
            let pin = WeightsPin {
                weights_ref: JsString::from(spec.weights_ref.as_str()),
                revision: revision.clone(),
                recorded_at: JsString::from(now_iso().as_str()),
                origin: Some(WeightsPinOrigin::Disk),
            };
            match record_weights_pin(&lock_path, &spec.id, &pin, true) {
                Ok(false) => return made(spec, AdoptionOutcome::AlreadyPinned, None),
                Err(error) => {
                    let detail = error.to_string();
                    warn(format!(
                        "assets-local: could not pin the cached {} weights: {detail}",
                        spec.id
                    ));
                    return made(spec, AdoptionOutcome::WriteFailed, Some(detail));
                }
                Ok(true) => {}
            }
            let line = format!(
                "assets-local: pinned {} weights ({}) to the cached commit {revision} \
                 ({detail}) in {WEIGHTS_LOCK_FILE}",
                spec.id, spec.weights_ref
            );
            let _ = get_logger_safe().info(line.as_str(), None);
            WeightsAdoption {
                revision: Some(revision),
                ..made(spec, AdoptionOutcome::Adopted, Some(detail))
            }
        })
        .collect()
}

thread_local! {
    /// Install roots already adopted. Per root: the root is read at call time.
    static ADOPTION_DONE: RefCell<HashSet<String>> = RefCell::default();
}

pub(super) fn adopt_downloaded_weights_once() {
    if ADOPTION_DONE.with_borrow_mut(|done| done.insert(layout::weights_lock())) {
        let _ = adopt_downloaded_weights(&LOCAL_MODEL_CATALOG);
    }
}
