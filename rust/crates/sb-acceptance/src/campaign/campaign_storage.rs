//! `campaign/campaign-storage.ts`: SQLite persistence for campaigns. Milestones ride as a JSON
//! column. The scope gate adds the requirement ledger as a column, the canonical bytes of the
//! system's acceptance files, and an append-only log of every verdict the judge reached with
//! the input that reached it.
//!
//! Every method is synchronous, as in the original: a call waits for the database thread.

mod acceptance_blobs;
mod assumption_log;
pub mod codec;
mod judgement_log;
mod records;
pub(crate) mod repo;
mod row;
mod schema;

pub use assumption_log::{Assumption, AssumptionEntry};
pub use records::{
    InputExtras, JudgementEntry, StoredAcceptance, StoredCampaign, StoredJudgement, StoredRaw,
};
pub use repo::Requester;
pub use row::check_faults_of;
pub use schema::{CampaignStorage, CampaignStorageOptions};

/// What a storage call throws.
#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("{0}")]
    Db(#[from] sb_sqlite::DbError),
    #[error("{0}")]
    Refused(String),
}
