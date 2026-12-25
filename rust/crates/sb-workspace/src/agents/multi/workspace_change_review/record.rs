//! Recording, called by the lease commit.

use sb_js::JsString;
use sb_log::logger::{Meta, MetaValue, get_logger_safe};
use sb_rt::date_now;

use super::model::{ChangeReviewRecord, ChangeReviewStatus, ReviewedChange, ReviewedHistory};
use super::store::{MAX_CHANGE_REVIEWS, prune_change_reviews, write_change_review};
use crate::fsx;

#[derive(Clone, Debug, Default)]
pub struct RecordChangeReviewInput {
    pub project_root: String,
    pub review_id: String,
    pub lease_id: JsString,
    pub label: Option<JsString>,
    pub task_id: Option<JsString>,
    pub changes: Vec<ReviewedChange>,
    pub history: Option<ReviewedHistory>,
}

/// Persist what a commit published. Returns the record, or nothing when there was nothing to
/// review or it could not be written.
pub fn record_change_review(input: RecordChangeReviewInput) -> Option<ChangeReviewRecord> {
    if input.changes.is_empty() && input.history.as_ref().is_none_or(|h| h.commits.is_empty()) {
        return None;
    }
    let record = ChangeReviewRecord {
        review_id: input.review_id.clone(),
        project_root: fsx::resolve(&[&input.project_root]),
        lease_id: input.lease_id,
        label: input.label,
        task_id: input.task_id,
        created_at: date_now(),
        changes: input.changes,
        history: input.history,
        status: ChangeReviewStatus::Open,
        resolved_at: None,
    };
    let written = write_change_review(&record).and_then(|()| {
        // The previous copies are disk in the user's project; the window is bounded here.
        prune_change_reviews(&input.project_root, MAX_CHANGE_REVIEWS)
    });
    if let Err(error) = written {
        let meta: Meta = [
            ("reviewId", MetaValue::from(input.review_id)),
            ("error", MetaValue::from(error.to_string())),
        ]
        .into_iter()
        .collect();
        // The commit whose files already landed does not fail on this.
        let _ = get_logger_safe().error(
            "Change review could not be recorded — this run's changes cannot be undone from the portal",
            Some(meta),
        );
        return None;
    }
    Some(record)
}
