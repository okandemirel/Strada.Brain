//! `/vault`.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::vault::vault_interface::IVault;
use sb_js::number::number_to_string;
use sb_rt::start;

use super::super::ports::VaultLookup;
use super::dispatch::{CommandHandler, lossy, lower, said};
use crate::js::awaited;
use sb_js::JsString;

/// The vaults a command names: the one of the id, or all of them.
fn select_vaults(
    registry: &dyn VaultLookup,
    vault_id: Option<&JsString>,
) -> Result<Vec<Rc<dyn IVault>>, AppError> {
    match vault_id {
        Some(id) => Ok(registry.get(&id.to_string_lossy())?.into_iter().collect()),
        None => registry.list(),
    }
}

impl CommandHandler {
    pub(super) async fn handle_vault(
        &self,
        chat_id: &str,
        words: &[JsString],
    ) -> Result<(), AppError> {
        let args = &lossy(words);
        let subcommand = lower(args, 0).unwrap_or_else(|| "status".to_owned());
        match subcommand.as_str() {
            "status" => awaited(self.handle_vault_status(chat_id, said(words, 1))).await,
            "sync" => awaited(self.handle_vault_sync(chat_id, said(words, 1))).await,
            "init" => {
                let target = args.get(1..).unwrap_or_default().join(" ");
                awaited(self.handle_vault_init(chat_id, sb_js::trim(&target))).await
            }
            _ => {
                self.say(
                    chat_id,
                    "Usage: /vault status [id] | /vault init <path|id> | /vault sync [id]",
                )
                .await
            }
        }
    }

    async fn vault_registry_or_notify(
        &self,
        chat_id: &str,
    ) -> Result<Option<Rc<dyn VaultLookup>>, AppError> {
        let registry = self.wired(|w| w.vault_registry.clone());
        if registry.is_none() {
            self.say(
                chat_id,
                "Vault unavailable: no vault registry is attached to this session.",
            )
            .await?;
        }
        Ok(registry)
    }

    async fn no_vaults(&self, chat_id: &str, vault_id: Option<&JsString>) -> Result<(), AppError> {
        match vault_id {
            Some(id) => self.say_about(chat_id, "vault not found: ", id, "").await,
            None => self.say(chat_id, "no vaults registered").await,
        }
    }

    async fn handle_vault_status(
        &self,
        chat_id: &str,
        vault_id: Option<&JsString>,
    ) -> Result<(), AppError> {
        let Some(registry) = awaited(self.vault_registry_or_notify(chat_id)).await? else {
            return Ok(());
        };
        let vaults = select_vaults(&*registry, vault_id)?;
        if vaults.is_empty() {
            return self.no_vaults(chat_id, vault_id).await;
        }
        let mut lines = Vec::with_capacity(vaults.len());
        for vault in &vaults {
            let stats = awaited(vault.stats()).await?;
            lines.push(format!(
                "{}: {} files, {} chunks, {}B",
                vault.id(),
                number_to_string(stats.file_count),
                number_to_string(stats.chunk_count),
                number_to_string(stats.db_bytes)
            ));
        }
        let text = format!("*Vault Status*\n\n{}", lines.join("\n"));
        self.markdown(chat_id, &text).await
    }

    async fn handle_vault_sync(
        &self,
        chat_id: &str,
        vault_id: Option<&JsString>,
    ) -> Result<(), AppError> {
        let Some(registry) = awaited(self.vault_registry_or_notify(chat_id)).await? else {
            return Ok(());
        };
        let vaults = select_vaults(&*registry, vault_id)?;
        if vaults.is_empty() {
            return self.no_vaults(chat_id, vault_id).await;
        }
        let mut lines = Vec::with_capacity(vaults.len());
        for vault in &vaults {
            let result = awaited(vault.sync()).await?;
            let failed = if result.failed > 0.0 {
                format!(
                    ", {} path(s) failed to reindex",
                    number_to_string(result.failed)
                )
            } else {
                String::new()
            };
            lines.push(format!(
                "{}: {} file(s) reindexed{failed} in {}ms",
                vault.id(),
                number_to_string(result.changed),
                number_to_string(result.duration_ms)
            ));
        }
        let text = format!("*Vault Sync*\n\n{}", lines.join("\n"));
        self.markdown(chat_id, &text).await
    }

    async fn handle_vault_init(&self, chat_id: &str, target: &str) -> Result<(), AppError> {
        let Some(registry) = awaited(self.vault_registry_or_notify(chat_id)).await? else {
            return Ok(());
        };
        if target.is_empty() {
            return self.say(chat_id, "Usage: /vault init <path|id>").await;
        }

        // The `try` takes in the confirmation too.
        let done = match init_vault(&registry, target).await {
            Ok(vault) => {
                self.say(chat_id, &format!("vault {} initialized", vault.id()))
                    .await
            }
            Err(error) => Err(error),
        };
        match done {
            Ok(()) => Ok(()),
            Err(error) => {
                let text = format!("vault init failed: {}", error.message);
                self.say(chat_id, &text).await
            }
        }
    }
}

async fn init_vault(
    registry: &Rc<dyn VaultLookup>,
    target: &str,
) -> Result<Rc<dyn IVault>, AppError> {
    let vault = match registry.get(target)? {
        Some(vault) => vault,
        None => awaited(Rc::clone(registry).create_and_register(target.to_owned())).await?,
    };
    // Tracked so the agent's vault hint and the portal see it indexing.
    let init = start({
        let vault = vault.clone();
        async move { vault.init().await }
    });
    registry.track_init(&vault, init.clone());
    init.await?;
    if let Some(watching) = vault.start_watch(None) {
        awaited(watching).await?;
    }
    Ok(vault)
}
