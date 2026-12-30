//! What both publication paths do with a lease's commit, and what existed before a run.

use hashlink::LinkedHashSet;
use sb_rt::start;
use sb_workspace::tasks::background_executor_git::list_integration_branches;

use super::scheduler::BackgroundExecutor;

impl BackgroundExecutor {
    /// The integration branches that exist before a run starts: the run's delivery never
    /// merges one of them. `None` when the source root cannot be read.
    pub(super) async fn snapshot_integration_baseline(&self) -> Option<LinkedHashSet<String>> {
        let root = self.project_path.clone().filter(|root| !root.is_empty())?;
        let listed = start(list_integration_branches(root)).await.ok()?;
        Some(listed.into_iter().collect())
    }
}
