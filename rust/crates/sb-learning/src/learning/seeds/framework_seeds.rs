//! `learning/seeds/framework-seeds.ts`: the conventions of every installed Strada package.

use std::future::ready;

use sb_config::config::strada_deps::StradaDepsStatus;
use sb_rt::{start, yield_now};

use super::strada_core_seeds::seed_strada_conventions;
use super::strada_mcp_seeds::seed_mcp_conventions;
use super::strada_modules_seeds::seed_modules_conventions;
use crate::learning::storage::learning_storage::{LearningStorage, LearningStorageError};

/// The ticks of awaiting an `async` function that returns another one's promise, as the two
/// optional packages' functions do: two more than the one of a ready value.
async fn settled_through_another_promise() {
    let inner = start(ready(()));
    yield_now().await;
    yield_now().await;
    inner.await;
}

/// Core is always seeded; Modules and MCP only when detected as installed.
pub async fn seed_all_framework_conventions(
    storage: LearningStorage,
    strada_deps: Option<StradaDepsStatus>,
) -> Result<(), LearningStorageError> {
    let core = seed_strada_conventions(&storage);
    start(ready(())).await;
    core?;

    if strada_deps.as_ref().is_some_and(|d| d.modules_installed) {
        let modules = seed_modules_conventions(&storage);
        settled_through_another_promise().await;
        modules?;
    }

    if strada_deps.as_ref().is_some_and(|d| d.mcp_installed) {
        let mcp = seed_mcp_conventions(&storage);
        settled_through_another_promise().await;
        mcp?;
    }
    Ok(())
}
