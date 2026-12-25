//! `memory/unified/migration.ts`: brings the file store's `memory.json` and `analysis.json`
//! into the AgentDB memory.
//!
//! What the files hold is read as the original reads it: any JSON, with the `TypeError`s of
//! JavaScript where a member is not what the code expects.

mod backup;
mod entry_mapper;
mod legacy_format;
mod migration_ledger;
mod runner;

pub use legacy_format::{MIGRATION_MARKER, MIGRATION_PROGRESS};
pub use runner::{MemoryMigrator, MigrationPreview, run_automatic_migration};

use std::rc::Rc;

use sb_contracts::memory::unified::unified_memory_interface::NewUnifiedEntry;
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::Value;

use super::agentdb_memory::AgentDbMemory;

/// `targetMemory`, of which the migration calls `storeEntry` alone. The outer error is a
/// rejection, the inner one an error result.
pub trait MigrationTarget: 'static {
    fn store_entry(
        &self,
        entry: NewUnifiedEntry,
    ) -> LocalFuture<'static, Result<Result<(), AppError>, AppError>>;
}

impl MigrationTarget for AgentDbMemory {
    fn store_entry(
        &self,
        entry: NewUnifiedEntry,
    ) -> LocalFuture<'static, Result<Result<(), AppError>, AppError>> {
        // An entry without content (an analysis file with no `analysis`) cannot be embedded:
        // the product's embedder refuses `undefined` and so does the fallback for it.
        if entry.entry.read_from.get("content") == Some(&Value::Undefined) {
            let error = crate::memory::js_values::type_error(
                "Cannot read properties of undefined (reading 'length')",
            );
            return Box::pin(std::future::ready(Ok(Err(error))));
        }
        let this = self.clone();
        Box::pin(async move { Ok(AgentDbMemory::store_entry(&this, entry).await.map(|_| ())) })
    }
}

/// `"age" | "all-persistent" | "all-ephemeral"`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum TierAssignment {
    #[default]
    Age,
    AllPersistent,
    AllEphemeral,
}

/// Default maximum entries to migrate (sum of tier limits: 100+1000+10000).
const DEFAULT_MAX_ENTRIES: f64 = 11100.0;

/// `MigrationConfig`, without the options nothing sets.
#[derive(Clone)]
pub struct MigrationConfig {
    /// The directory with the legacy files.
    pub source_path: String,
    pub target_memory: Rc<dyn MigrationTarget>,
    pub tier_assignment: TierAssignment,
    /// Keeps the index from overflowing; 11100 when absent.
    pub max_entries: Option<f64>,
}
