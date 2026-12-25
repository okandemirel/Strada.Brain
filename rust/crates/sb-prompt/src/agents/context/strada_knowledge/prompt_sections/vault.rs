//! What the vault holds: the usage hint and the vault-derived project context.

use std::collections::HashSet;
use std::rc::Rc;

use sb_contracts::LocalFuture;
use sb_contracts::vault::vault_interface::{IVault, VaultQuery};
use sb_js::JsString;
use sb_js::number::number_to_string;
use sb_log::logger::{Meta, MetaValue, get_logger_safe};
use sb_rt::{all, start};
use sb_security::security::prompt_injection::sanitize_retrieval_content;

use crate::error::PromptError;
use crate::js;

/// What the project's vault actually holds, for an evidence-bearing hint.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VaultAvailability {
    /// Files indexed for this project.
    pub indexed_file_count: f64,
    /// Framework sources present in the index.
    pub framework_file_count: f64,
    /// The first index is still running.
    pub indexing: bool,
}

/// Tells the agent what the vault holds; empty without a vault.
pub fn build_tool_usage_hints(vault: Option<&VaultAvailability>) -> String {
    let Some(vault) = vault else {
        return String::new();
    };

    if vault.indexing {
        return "\n## Tool Usage Hints\n\
- This project's vault is still being indexed. `vault_search` works, but its results may be partial \
until indexing finishes; when it misses, use `glob_search`/`grep_search`/`file_read`.\n"
            .to_owned();
    }

    if vault.indexed_file_count <= 0.0 {
        return "\n## Tool Usage Hints\n\
- This project is NOT indexed in the vault. Use `glob_search`/`grep_search`/`file_read` \
for code lookup; `vault_search` cannot answer questions about this project.\n"
            .to_owned();
    }

    let framework = if vault.framework_file_count > 0.0 {
        format!(
            " — including {} framework source files (Strada.Core/Modules)",
            number_to_string(vault.framework_file_count)
        )
    } else {
        String::new()
    };
    format!(
        "\n## Tool Usage Hints\n\
- This project is indexed in the vault: {} files{framework}, \
searchable by symbol, type name, or natural language, returning ranked chunks with \
file path and line range.\n\
- Start code and symbol lookup with `vault_search`. Reach for `glob_search`/`grep_search`/\
`file_read` when you need exact bytes, a directory listing, or something the vault missed.\n\
- The index covers the project as it stands on disk. Files you write during this task may not \
be in it yet — read those back with `file_read`, not `vault_search`.\n",
        number_to_string(vault.indexed_file_count)
    )
}

/// One hit of a vault, as far as the prompt shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderHit {
    pub path: String,
    pub content: JsString,
    pub start_line: Option<f64>,
    pub end_line: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VaultResults {
    pub id: Option<String>,
    pub hits: Vec<RenderHit>,
}

/// The vault hits as prompt text, each vault's best first, under one cap (default 48 000).
pub fn render_vault_context(
    results: &[VaultResults],
    max_total_chars: Option<f64>,
) -> Result<JsString, PromptError> {
    let max_total = max_total_chars.unwrap_or(48_000.0);
    let mut lines: Vec<JsString> = Vec::new();
    let mut total = 0.0;
    // Identity is vault + path + span.
    let mut seen: HashSet<Vec<u16>> = HashSet::new();
    let max_hits = results.iter().map(|r| r.hits.len()).max().unwrap_or(0);
    'outer: for rank in 0..max_hits {
        for r in results {
            let Some(hit) = r.hits.get(rank) else {
                continue;
            };
            let span = match hit.start_line {
                None => String::new(),
                Some(start) => match hit.end_line {
                    None => format!(":{}", number_to_string(start)),
                    Some(end) => {
                        format!(":{}-{}", number_to_string(start), number_to_string(end))
                    }
                },
            };
            let id = r.id.as_deref().unwrap_or_default();
            let identity = js::units(&format!("{id}\u{0}{}{span}", hit.path));
            if !seen.insert(identity) {
                continue;
            }
            // Vault chunks are user-controlled content going into the system prompt.
            let safe = sanitize_retrieval_content(hit.content.clone(), "strada-knowledge-vault")?;
            let label = if id.is_empty() {
                String::new()
            } else {
                format!("[{id}] ")
            };
            let block = js::concat(&[
                &js::units(&format!("\n### {label}{}{span}\n```\n", hit.path)),
                safe.units(),
                &js::units("\n```"),
            ]);
            if total + block.len() as f64 > max_total {
                break 'outer;
            }
            total += block.len() as f64;
            lines.push(block);
        }
    }
    Ok(js::join(&lines, "\n"))
}

/// A registered vault, as far as the project context asks it.
pub trait ProjectVault {
    fn id(&self) -> String;

    /// `query(q)`: the hits, or what it rejected with.
    fn query(&self, q: VaultQuery) -> LocalFuture<'static, Result<Vec<RenderHit>, PromptError>>;
}

/// A vault of the registry.
pub struct ContractVault(pub Rc<dyn IVault>);

impl ProjectVault for ContractVault {
    fn id(&self) -> String {
        self.0.id().to_string()
    }

    fn query(&self, q: VaultQuery) -> LocalFuture<'static, Result<Vec<RenderHit>, PromptError>> {
        let vault = self.0.clone();
        Box::pin(async move {
            let result = vault
                .query(q)
                .await
                .map_err(|e| PromptError::Thrown(e.message))?;
            Ok(result
                .hits
                .into_iter()
                .map(|h| RenderHit {
                    path: h.chunk.path,
                    content: h.chunk.content,
                    start_line: Some(h.chunk.start_line),
                    end_line: Some(h.chunk.end_line),
                })
                .collect())
        })
    }
}

pub struct VaultProjectContextInput {
    /// `vaultRegistry.list()`.
    pub vaults: Box<dyn Fn() -> Vec<Rc<dyn ProjectVault>>>,
    pub user_message: JsString,
    pub context_budget: Option<f64>,
    /// Files the run is working on; they seed the vault's graph re-rank.
    pub focus_files: Option<Vec<String>>,
}

/// The file paths a message names, at most eight.
pub fn focus_files_from_message(text: &JsString) -> Result<Vec<String>, PromptError> {
    let named = js::re(
        r#"(?:^|[\s"'`(])((?:[A-Za-z0-9_.-]+\/)+[A-Za-z0-9_.-]+\.(?:cs|unity|prefab|asset|asmdef|json|md|shader|hlsl|cginc|uxml|uss))\b"#,
        "gu",
    )?;
    let dot = js::re(r"^\.\/", "u")?;
    let mut found: Vec<String> = Vec::new();
    for m in js::all_group1(&named, text)? {
        // The expression matches ASCII only.
        let path = js::replace(&dot, &m, "")?.to_string_lossy();
        if !path.is_empty() && !found.contains(&path) {
            found.push(path);
        }
    }
    found.truncate(8);
    Ok(found)
}

/// `Math.max`, where `NaN` stays.
fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

/// The vault-derived project context. A vault whose query fails is left out.
pub async fn build_vault_project_context(
    input: VaultProjectContextInput,
) -> Result<JsString, PromptError> {
    let vaults = (input.vaults)();
    if vaults.is_empty() {
        return Ok(JsString::new());
    }
    // The context budget is global and split across the vaults.
    let global = input.context_budget.unwrap_or(4000.0);
    let per_vault = js_max(800.0, (global / vaults.len() as f64).ceil());
    let mut focus: Vec<String> = Vec::new();
    let named = focus_files_from_message(&input.user_message)?;
    for path in input
        .focus_files
        .unwrap_or_default()
        .into_iter()
        .chain(named)
    {
        if !focus.contains(&path) {
            focus.push(path);
        }
    }
    let tasks = vaults
        .iter()
        .map(|v| {
            start(v.query(VaultQuery {
                text: input.user_message.clone(),
                top_k: Some(8.0),
                budget_tokens: Some(per_vault),
                focus_files: (!focus.is_empty()).then(|| focus.clone()),
                ..VaultQuery::default()
            }))
        })
        .collect();
    let settled = all(tasks).await;
    let mut results = Vec::new();
    for (vault, outcome) in vaults.iter().zip(settled) {
        match outcome {
            Ok(hits) => results.push(VaultResults {
                id: Some(vault.id()),
                hits,
            }),
            Err(error) => {
                let mut meta = Meta::new();
                meta.insert("op", MetaValue::from("build-vault-project-context"));
                meta.insert("vaultId", MetaValue::from(vault.id().as_str()));
                meta.insert("error", MetaValue::from(error.to_string()));
                get_logger_safe().debug(
                    "[vault] project-context query rejected, vault skipped",
                    Some(meta),
                )?;
            }
        }
    }
    // ~4 chars/token: the render cap enforces the same global budget in chars.
    render_vault_context(&results, Some(global * 4.0))
}
