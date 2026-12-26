//! `agents/tools/vault-write-note-tool.ts`.

use std::future::ready;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::traits::VaultDirectory;
use sb_contracts::vault::vault_interface::{IVault, VaultKind};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::path::is_absolute;
use sb_retrieval::vault::path_policy::normalize_vault_rel_path;
use sb_rt::{date_now, start};
use sb_security::security::framework_package_path::{
    framework_package_write_refusal, is_unity_manifest_path, strada_manifest_change_refusal,
};
use sb_security::vault::path_policy::canonical_vault_path;

use super::fsx;
use super::js::{fail, join, join_with, js_error, relative, resolve, schema};
use super::vault_not_found::vault_not_found;
use super::vault_shared::{if_there, text_of, timed, unavailable};

/// Bootstrap's own test for "this vault indexes the project": rooted at it, or
/// a project-code vault above it. A self, Obsidian or knowledge vault above the
/// project only contains it, and writing there puts the note in another tree.
fn owns_project(vault: &Rc<dyn IVault>, project_root: &str) -> bool {
    vault.kind() == VaultKind::UnityProject
        || canonical_vault_path(&vault.root_path()) == canonical_vault_path(project_root)
}

/// Where a note may land: the project, and the lease standing in for it.
fn project_roots(context: &ToolContext) -> Vec<String> {
    [
        context.source_project_path.as_deref(),
        Some(context.project_path.as_str()),
    ]
    .into_iter()
    .flatten()
    .filter(|path| !path.is_empty())
    .map(str::to_owned)
    .collect()
}

fn is_inside_or_equal(root: &str, child: &str) -> bool {
    let rel = relative(root, child);
    rel.is_empty() || (!rel.starts_with("..") && !is_absolute(&rel))
}

/// The project root `vault` lies in, judged by the real form of both.
fn home_of(vault: &Rc<dyn IVault>, roots: &[String]) -> Option<String> {
    let vault_root = canonical_vault_path(&vault.root_path());
    let real: Vec<String> = roots.iter().map(|r| canonical_vault_path(r)).collect();
    real.into_iter()
        .find(|root| is_inside_or_equal(root, &vault_root))
}

/// Why no note may go into `vault` at all: it lies outside the project, or it is one of the
/// project's framework packages.
fn vault_root_refusal(
    vault: &Rc<dyn IVault>,
    roots: &[String],
) -> Result<Option<String>, AppError> {
    let Some(home) = home_of(vault, roots) else {
        return Ok(Some(format!(
            "vault {} is rooted at {}, outside this project: notes go into the project's own \
             vaults. A framework checkout or another tree is read, never written.",
            vault.id(),
            vault.root_path()
        )));
    };
    let rel = relative(&home, &canonical_vault_path(&vault.root_path()));
    framework_package_write_refusal(&rel).map_err(js_error)
}

/// Why this note may not be written: its vault (above), or where it lands —
/// inside a framework package, or on the manifest with its Strada lines
/// changed.
async fn note_write_refusal(
    vault: Rc<dyn IVault>,
    rel_path: String,
    content: JsString,
    roots: Vec<String>,
) -> Result<Option<String>, AppError> {
    if let Some(refusal) = vault_root_refusal(&vault, &roots)? {
        return Ok(Some(refusal));
    }
    // A vault without a home was refused above.
    let home = home_of(&vault, &roots).unwrap_or_default();
    let target = resolve(&[
        &canonical_vault_path(&vault.root_path()),
        &normalize_vault_rel_path(&rel_path),
    ]);
    let rel = relative(&home, &target);
    if let Some(refusal) = framework_package_write_refusal(&rel).map_err(js_error)? {
        return Ok(Some(refusal));
    }
    if !is_unity_manifest_path(&rel).map_err(js_error)? {
        return Ok(None);
    }
    let before = ready(fsx::read_utf8(&target).ok()).await;
    strada_manifest_change_refusal(before.as_deref(), Some(&content.to_string_lossy()))
        .map_err(js_error)
}

/// The vaults a note goes to, or the answer that refuses it.
fn targets(
    registry: &Rc<dyn VaultDirectory>,
    context: &ToolContext,
    vault_id: Option<&JsString>,
) -> Result<Result<Vec<Rc<dyn IVault>>, ToolExecutionResult>, AppError> {
    if let Some(id) = vault_id {
        return Ok(match registry.resolve(id.to_string_lossy())? {
            Some(vault) => Ok(vec![vault]),
            None => Err(fail(vault_not_found(id, &registry.ids()?))),
        });
    }
    // sourceProjectPath first: under a workspace lease `projectPath` is the
    // lease directory, which no vault is registered against. An unresolved
    // project is a refusal.
    let lookup = context
        .source_project_path
        .as_deref()
        .filter(|path| !path.is_empty())
        .unwrap_or(&context.project_path);
    let owner = if lookup.is_empty() {
        None
    } else {
        registry.resolve_vault_for_path(lookup.to_owned(), Some(lookup.to_owned()))?
    };
    if let Some(owner) = owner.filter(|owner| owns_project(owner, lookup)) {
        return Ok(Ok(vec![owner]));
    }
    if registry.ids()?.is_empty() {
        return Ok(Err(fail("no vaults registered")));
    }
    // Only the vaults a note may go to.
    let roots = project_roots(context);
    let mut ids: Vec<JsString> = Vec::new();
    for vault in registry.list()? {
        if vault_root_refusal(&vault, &roots)?.is_none() {
            ids.push(vault.id().as_str().into());
        }
    }
    Ok(Err(fail(if ids.is_empty() {
        "Error: no vault this project may write notes into is registered, so nothing was written."
            .into()
    } else {
        join(&[
            &"Error: no vault is registered for this project, so nothing was written. Pass vaultId to choose one: ".into(),
            &join_with(&ids, ", "),
        ])
    })))
}

/// `reindexFile?` then `regenerateCanvas?`.
async fn refresh(vault: &Rc<dyn IVault>, path: &str) -> Result<(), AppError> {
    if let Some(call) = vault.reindex_file(path.to_owned()) {
        start(call).await?;
    }
    let canvas = Rc::clone(vault);
    let regenerate = start(async move {
        match canvas.regenerate_canvas() {
            Some(call) => Some(call.await),
            None => None,
        }
    });
    if let Some(regenerated) = if_there(regenerate).await {
        regenerated?;
    }
    Ok(())
}

/// `VaultWriteNoteTool`.
#[derive(Default)]
pub struct VaultWriteNoteTool;

impl VaultWriteNoteTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for VaultWriteNoteTool {
    fn name(&self) -> String {
        "vault_write_note".to_owned()
    }

    fn description(&self) -> String {
        "Write a note or markdown file into a vault. \
         Use this to persist agent analysis, summaries, decisions, or incident reports \
         so they appear in the vault graph and Obsidian. \
         The path should use forward slashes and include the .md extension. \
         Notes written via this tool are immediately searchable in the vault and visible in the graph."
            .to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"path":{"type":"string","description":"Vault-relative file path (e.g. \"analysis/PlayerModule.md\")."},"content":{"type":"string","description":"Markdown content to write."},"vaultId":{"type":"string","description":"Target vault id. Omit to write to the project vault. Only the project's own vaults take notes; a framework vault is read, never written."}},"required":["path","content"]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        // The project vault writes into the project tree, so the tool refuses on
        // its own rather than trusting every dispatch path to have filtered it.
        if context.read_only {
            return Ok(fail(
                "Error: writing vault notes is disabled in read-only mode",
            ));
        }
        let Some(registry) = context.vault_registry.clone() else {
            return Ok(unavailable());
        };

        let path = text_of(&input, "path")
            .map(JsString::to_string_lossy)
            .unwrap_or_default();
        let content = text_of(&input, "content")
            .cloned()
            .unwrap_or_else(|| "".into());
        let vault_id = text_of(&input, "vaultId").filter(|id| !id.is_empty());

        if path.is_empty() {
            return Ok(fail("Error: 'path' is required"));
        }
        if content.is_empty() {
            return Ok(fail("Error: 'content' is required"));
        }

        let target_vaults = match targets(&registry, &context, vault_id)? {
            Ok(vaults) => vaults,
            Err(answer) => return Ok(answer),
        };

        for vault in &target_vaults {
            let refusal = start(note_write_refusal(
                Rc::clone(vault),
                path.clone(),
                content.clone(),
                project_roots(&context),
            ))
            .await?;
            if let Some(refusal) = refusal {
                return Ok(fail(format!("Error: {refusal}").as_str()));
            }
        }

        let started = date_now();
        let mut written: Vec<String> = Vec::new();
        let mut errors: Vec<String> = Vec::new();

        for vault in target_vaults {
            let writer = Rc::clone(&vault);
            let (at, text) = (path.clone(), content.clone());
            let call = start(async move {
                match writer.write_file(&at, &text) {
                    Some(call) => Some(call.await),
                    None => None,
                }
            });
            match if_there(call).await {
                None => {
                    errors.push(format!("{}: writeFile not supported", vault.id()));
                    continue;
                }
                Some(Err(error)) => {
                    errors.push(format!("{}: {}", vault.id(), error.message));
                    continue;
                }
                Some(Ok(())) => {}
            }
            // The note is on disk from here on; a failed reindex only leaves the
            // index behind and must not read as a failed write.
            written.push(vault.id());
            if let Err(error) = refresh(&vault, &path).await {
                errors.push(format!(
                    "{}: written but not reindexed: {}",
                    vault.id(),
                    error.message
                ));
            }
        }

        if written.is_empty() {
            let mut answer = timed(
                format!("write failed for all vaults:\n{}", errors.join("\n")).as_str(),
                date_now() - started,
                None,
                Vec::new(),
            );
            answer.is_error = Some(true);
            return Ok(answer);
        }

        let warnings = if errors.is_empty() {
            String::new()
        } else {
            format!("\n(warnings: {})", errors.join(", "))
        };
        Ok(timed(
            format!("written to {}{warnings}", written.join(", ")).as_str(),
            date_now() - started,
            None,
            vec![("vaultsWritten", Value::Number(written.len() as f64))],
        ))
    }
}

impl ITool for VaultWriteNoteTool {}
