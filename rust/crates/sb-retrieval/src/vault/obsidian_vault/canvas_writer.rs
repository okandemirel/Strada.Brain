//! `graph.canvas`, whose failure is reported with paths redacted.

use sb_contracts::AppError;
use sb_contracts::vault::vault_interface::VaultCanvasStatus;
use sb_js::json;
use sb_rt::start;

use super::super::unity_project_vault::{publish, serialized_canvas};
use super::super::vault_core::{meta, reentrancy, warn};
use super::ObsidianVault;

async fn write(vault: ObsidianVault) -> VaultCanvasStatus {
    let core = &vault.0.core;
    let written: Result<Option<String>, AppError> = match serialized_canvas(core) {
        // Read back before the old file is touched.
        Ok(text) => match json::parse(&text) {
            Err(error) => Ok(Some(error.message)),
            Ok(_) => start(publish(core.canvas_path.clone(), text))
                .await
                .map(|()| None),
        },
        Err(error) => Err(error),
    };
    match written {
        Ok(None) => VaultCanvasStatus {
            ok: true,
            error: None,
        },
        Ok(Some(message)) => {
            warn(
                "[obsidian-vault] canvas JSON validation failed; leaving old canvas intact",
                Some(meta([
                    ("vaultId", core.id.as_str().into()),
                    ("op", "regenerateCanvas".into()),
                    ("error", message.as_str().into()),
                ])),
            );
            VaultCanvasStatus {
                ok: false,
                error: Some(format!("validation_failed: {message}")),
            }
        }
        Err(error) => {
            // The message holds absolute paths: logged as it is, returned redacted.
            let redacted = vault.redact(&error.message);
            warn(
                "[obsidian-vault] canvas regen failed",
                Some(meta([
                    ("vaultId", core.id.as_str().into()),
                    ("op", "regenerateCanvas".into()),
                    ("error", error.message.as_str().into()),
                ])),
            );
            VaultCanvasStatus {
                ok: false,
                error: Some(redacted),
            }
        }
    }
}

/// `regenerateCanvasWithStatus`: one at a time.
pub(super) async fn regenerate(vault: ObsidianVault) -> Result<VaultCanvasStatus, AppError> {
    let held = vault.clone();
    let run = vault.0.core.canvas_lock.run(move || write(held));
    run.await.map_err(reentrancy)
}
