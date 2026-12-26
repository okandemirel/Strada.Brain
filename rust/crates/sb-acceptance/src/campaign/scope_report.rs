//! `campaign/scope-report.ts`: what the scope gate's ledger and verdicts say, in words a person
//! reads, and the decisions only a person may make about them. No file, clock, process or storage
//! of its own.

pub use super::scope::rejudge::{
    RecordedTip, RejudgeDeps, RejudgedFrom, RejudgedMilestone, StampDecoder, format_rejudge,
    rejudge_campaign,
};
pub use super::scope::report::{
    MilestoneScopeReport, campaign_scope_block, describe_scope_verdict, format_rows,
    milestone_scope_report,
};
pub use super::scope::rows::{
    RowCounts, TEST_ROW_KINDS, count_rows, describe_row_counts, ledger_lines, owned_rows,
    queued_rows, row_blocks, row_ref,
};
pub use super::scope::waiver::{
    WaiverOutcome, WaiverRequest, apply_waiver, carry_waivers, dequeue_waived, rows_named_by,
};
