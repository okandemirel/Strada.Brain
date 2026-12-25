//! `agents/multi/workspace-change-review.ts`: change review and undo for what a run published
//! into the user's project.
//!
//! The pre-run bytes of every file a commit overwrote are kept under
//! `<project>/.strada/lease-changes/<reviewId>/previous/<rel>`; applied deletions are kept in
//! the lease's quarantine; replayed commits are undone by moving HEAD back with git's own
//! compare-and-swap. A person's later edit is reported and never overwritten, the preview writes
//! nothing, and an undo reverts everything it listed as ready or nothing.

mod confinement;
mod model;
mod preview;
mod record;
mod store;
mod undo;

pub use model::{
    CHANGE_REVIEW_DIRNAME, ChangeReviewRecord, ChangeReviewStatus, FileStamp, ReviewedChange,
    ReviewedHistory, UndoAction, change_review_dir, change_review_root, hash_buffer_hex, hash_file,
    is_review_id, previous_copy_path,
};
pub use preview::{
    HistoryState, UndoEntryPreview, UndoEntryState, UndoHistoryPreview, UndoOptions, UndoPreview,
    default_runner, preview_record, preview_undo,
};
pub use record::{RecordChangeReviewInput, record_change_review};
pub use store::{
    Decision, MAX_CHANGE_REVIEWS, RecordedDecision, RecordedDecisionOutcome, discard_change_review,
    keep_changes, keep_changes_exclusive, list_change_reviews, prune_change_reviews,
    read_change_review, read_decision_outcome, write_change_review, write_decision_outcome,
};
#[cfg(any(test, feature = "test-hooks"))]
pub use undo::refuse_renames_to;
pub use undo::{OnBlocked, UndoResult, UndoStatus, apply_undo};
