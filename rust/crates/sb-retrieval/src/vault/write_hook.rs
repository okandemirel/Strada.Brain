//! `vault/write-hook.ts`: after a write, reindex the file, waiting no longer than the budget.

use std::rc::Rc;

use sb_contracts::{AppError, LocalFuture};
use sb_js::number::number_to_string;
use sb_log::Meta;
use sb_rt::{race, sleep, start};

use super::node;

/// A vault that can reindex one file.
pub trait ReindexingVault {
    fn root_path(&self) -> String;

    fn reindex_file(&self, rel_path: String) -> LocalFuture<'static, Result<bool, AppError>>;
}

/// `logger.debug`.
pub type DebugLog = Rc<dyn Fn(&str, Meta)>;

pub struct WriteHook {
    pub vault: Rc<dyn ReindexingVault>,
    pub budget_ms: f64,
    pub logger: Option<DebugLog>,
}

impl WriteHook {
    /// Gives the warning when the reindex is still running after the budget. A reindex that
    /// fails within the budget fails this call.
    pub async fn after_write(&self, abs_or_rel_path: &str) -> Result<Option<String>, AppError> {
        let root = self.vault.root_path();
        let abs = if node::is_absolute(abs_or_rel_path) {
            abs_or_rel_path.to_owned()
        } else {
            node::resolve(&[&root, abs_or_rel_path])
        };
        let rel = node::relative(&root, &abs).replace('\\', "/");
        if rel.starts_with("..") {
            return Ok(None);
        }
        // The timer is armed before the reindex starts, and is never cleared.
        let timer = sleep(self.budget_ms);
        let timeout = start(async move {
            timer.await;
            None
        });
        let reindex = start(self.vault.reindex_file(rel.clone()));
        let work = start(async move { Some(reindex.await.map(|_| ())) });
        let won = race(vec![work.clone(), timeout]).await;
        match won.value {
            Some(outcome) => outcome.map(|()| None),
            None => {
                let logger = self.logger.clone();
                start(async move {
                    if let Some(Err(error)) = work.await
                        && let Some(debug) = logger
                    {
                        let mut meta = Meta::new();
                        meta.insert("error", error.message);
                        debug("Vault write-hook async work failed", meta);
                    }
                });
                Ok(Some(format!(
                    "vault may be stale for {rel} (reindex exceeded {}ms)",
                    number_to_string(self.budget_ms)
                )))
            }
        }
    }
}
