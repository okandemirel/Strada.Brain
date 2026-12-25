//! `agents/tools/obsidian-append-tool.ts`: content appended to an Obsidian note, at its end
//! (creating the note when missing) or at the end of a heading's section (note and heading must
//! exist).

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::JsString;
use sb_js::json::Object;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_rt::start;

use super::js::{fail, join, ok, schema, trimmed, type_error};
use super::vault_shared::{if_there, obsidian_vaults, text_of};

/// `ObsidianAppendTool`.
pub struct ObsidianAppendTool {
    registry: VaultRegistry,
}

impl ObsidianAppendTool {
    pub fn new(registry: VaultRegistry) -> Self {
        Self { registry }
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for ObsidianAppendTool {
    fn name(&self) -> String {
        "obsidian_append".to_owned()
    }

    fn description(&self) -> String {
        "Append content to an Obsidian note: under a heading (the note and the heading must already exist), \
         or without a heading at the end of the note, which is created if it does not exist. \
         Requires an obsidian vault to be registered and the Obsidian Local REST API plugin to be active."
            .to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r##"{"type":"object","properties":{"path":{"type":"string","description":"Vault-relative path to the note (e.g. \"Daily/2024-01-15.md\")."},"heading":{"type":"string","description":"Heading to append under, by its text (e.g. \"Notes\"; leading #s are ignored). A nested heading is its path from the top-level heading, e.g. \"2024-01-15::Notes\". If omitted, appends to end of file."},"content":{"type":"string","description":"Content to append."},"vaultId":{"type":"string","description":"Obsidian vault ID. Omit to use the first registered obsidian vault."}},"required":["path","content"]}"##,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        // Refuse on its own rather than trusting every dispatch path to filter it.
        if context.read_only {
            return Ok(fail(
                "Error: appending to Obsidian notes is disabled in read-only mode",
            ));
        }
        let path = text_of(&input, "path").map_or_else(|| "".into(), trimmed);
        if path.is_empty() {
            return Ok(fail("Error: 'path' is required"));
        }
        let content = text_of(&input, "content")
            .cloned()
            .unwrap_or_else(|| "".into());
        if content.is_empty() {
            return Ok(fail("Error: 'content' is required"));
        }
        let heading = text_of(&input, "heading")
            .map(trimmed)
            .filter(|heading| !heading.is_empty());

        let vaults = match obsidian_vaults(&self.registry, &input) {
            Ok(vaults) => vaults,
            Err(answer) => return Ok(answer),
        };
        // The list is never empty.
        let Some(vault) = vaults.into_iter().next() else {
            return Ok(fail("failed to append"));
        };

        let writer = Rc::clone(&vault);
        let (at, under, text) = (path.to_string_lossy(), heading.clone(), content);
        let call = start(async move {
            let call = match &under {
                Some(heading) => writer.append_to_heading(&at, heading, &text),
                None => writer.append_note(&at, &text),
            };
            match call {
                Some(call) => Some(call.await),
                None => None,
            }
        });
        // A method that is not there throws before there is anything to await.
        let written = if_there(call).await.unwrap_or_else(|| {
            Err(type_error(if heading.is_some() {
                "vault.appendToHeading is not a function"
            } else {
                // writeNote is a PUT, which replaced the whole note with this one line.
                "vault.appendNote is not a function"
            }))
        });
        let outcome = match written {
            Ok(outcome) => outcome,
            Err(error) => {
                return Ok(fail(join(&[
                    &JsString::from("failed to append to "),
                    &path,
                    &JsString::from(format!(": {}", error.message).as_str()),
                ])));
            }
        };
        let under = match &heading {
            Some(heading) => join(&[&" under \"".into(), heading, &"\"".into()]),
            None => "".into(),
        };
        let appended = join(&[
            &"appended to ".into(),
            &path,
            &under,
            &JsString::from(format!(" in vault {}", vault.id()).as_str()),
        ]);
        if !outcome.reindexed {
            // The entry is in the note: an error would have the agent append it again.
            let reason = outcome.reindex_error.as_deref().unwrap_or("undefined");
            let rest = format!(
                ", but not reindexed: {reason}. Do not append it again; vault_sync retries the index."
            );
            return Ok(ok(join(&[&appended, &rest.as_str().into()])));
        }
        Ok(ok(appended))
    }
}

impl ITool for ObsidianAppendTool {}
