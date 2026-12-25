//! `campaign/requirement-rows.ts`: the approved GDD read into the rows a milestone is judged on,
//! and each row given to the milestone that owns it. Everything here is code, not a model; the
//! text always comes in as an argument. Offsets and lengths are UTF-16 units.

mod assemble;
mod classify;
mod document;
mod extract;
mod ownership;
mod quantity;
mod quoted;
mod text;
mod vocabulary;
mod words;

pub use assemble::{
    ApprovedDocument, ExtractOptions, ExtractedRequirements, extract_requirement_rows,
    requirement_ledger_from,
};
pub use ownership::{
    AssignOptions, OwnerCandidate, OwnershipResult, assign_owners, is_planned_milestone,
};
pub use quoted::{
    AddOnlyOptions, AddOnlyRejection, AddOnlyResult, CompleteText, QuotedRows,
    RowsFromQuotesOptions, propose_rows_add_only, rows_from_quotes,
};

/// `CAMPAIGN_MAX_REQUIREMENT_ROWS`'s default.
pub const DEFAULT_MAX_REQUIREMENT_ROWS: f64 = 400.0;
/// One section cannot crowd out the rest of the document.
pub const DEFAULT_ROWS_PER_SECTION: f64 = 40.0;
/// The add-only pass takes at most this many rows from one chunk.
pub const ADD_ONLY_ROWS_PER_CHUNK: usize = 10;
/// A shorter quote names a thing, not a rule.
pub const ADD_ONLY_MIN_QUOTE_CHARS: usize = 20;
/// Share of the proposed requirement's content tokens its quote must carry.
pub const ADD_ONLY_MIN_OVERLAP: f64 = 0.6;
/// How a row the plan excluded says so.
pub const PLAN_EXCLUSION_PREFIX: &str = "excluded by the plan: ";
