//! `agents/tools/vault-search-tool.ts`: semantic, FTS or hybrid retrieval against the registered
//! vaults.
//!
//! Vault targeting: an explicit `vaultId` queries only that vault. Without one, a project path
//! that resolves to a registered vault queries that vault plus the knowledge vaults inside the
//! project; else every registered vault is queried, with a hint.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::traits::VaultDirectory;
use sb_contracts::vault::vault_interface::{
    IVault, VaultFileLang, VaultHit, VaultKind, VaultQuery, VaultQueryResult,
};
use sb_contracts::vault::vault_registry::VaultInitStatus;
use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, to_number};
use sb_js::{JsString, sort_by, to_lower_case};
use sb_log::{Meta, get_logger_safe};
use sb_retrieval::vault::path_policy::is_vault_inside_project;
use sb_retrieval::vault::query_pipeline::pack_by_budget;
use sb_rt::{all, date_now, start};
use sb_security::security::prompt_injection::sanitize_retrieval_content;
use sb_values::common::token_estimator::estimate_text_tokens;

use super::js::{join, join_with, js_error, member, ok, schema, to_js_string, trimmed};
use super::obsidian_search_tool::fixed;
use super::vault_not_found::vault_not_found;
use super::vault_shared::{registry_and_query, text_of, timed};

const DEFAULT_TOP_K: f64 = 8.0;
const MAX_TOP_K: f64 = 32.0;
const MIN_QUERY_LEN: usize = 2;

const NO_PROJECT_VAULT_HINT: &str = "No vault indexed for projectPath — querying all registered vaults. \
     Pass vaultId to scope the search explicitly.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Semantic,
    Fts,
    Hybrid,
}

struct Hit {
    file_path: String,
    start_line: f64,
    end_line: f64,
    content: JsString,
    score: f64,
    source: &'static str,
    vault_id: String,
}

struct Merged {
    hit: Hit,
    token_count: f64,
}

/// The hit as the mode shows it, `None` when it has no score in the asked channel.
fn project_hit(hit: &VaultHit, vault_id: &str, mode: Mode) -> Result<Option<Hit>, AppError> {
    let scores = &hit.scores;
    let (score, source) = match mode {
        Mode::Fts => match scores.fts {
            Some(fts) => (fts, "fts"),
            None => return Ok(None),
        },
        Mode::Semantic => match scores.hnsw {
            Some(hnsw) => (hnsw, "semantic"),
            None => return Ok(None),
        },
        Mode::Hybrid => (scores.rrf, "hybrid"),
    };
    Ok(Some(Hit {
        file_path: hit.chunk.path.clone(),
        start_line: hit.chunk.start_line,
        end_line: hit.chunk.end_line,
        // sec-H1: vault chunks feed directly into the LLM context.
        content: sanitize_retrieval_content(hit.chunk.content.clone(), "vault-search-tool")
            .map_err(js_error)?,
        score,
        source,
        vault_id: vault_id.to_owned(),
    }))
}

fn tokens_of(text: &JsString) -> f64 {
    estimate_text_tokens(&text.to_string_lossy())
}

/// `coerceStringArray`.
pub fn string_array(value: Option<&Value>) -> Option<Vec<JsString>> {
    let Some(Value::Array(items)) = value else {
        return None;
    };
    let values: Vec<JsString> = items
        .iter()
        .filter_map(|item| match item {
            Value::String(text) => Some(trimmed(text)).filter(|text| !text.is_empty()),
            _ => None,
        })
        .collect();
    Some(values).filter(|values| !values.is_empty())
}

/// `Number(input.topK ?? 8)`, clamped.
fn top_k(input: &Object) -> Result<f64, AppError> {
    let raw = match member(input, "topK") {
        None => DEFAULT_TOP_K,
        Some(Value::Number(n)) => *n,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(other) => to_number(&to_js_string(other)?.to_string_lossy()),
    };
    let finite = if raw.is_finite() { raw } else { DEFAULT_TOP_K };
    Ok(finite.clamp(1.0, MAX_TOP_K))
}

/// The options of the query beyond its text.
fn search_query(input: &Object, query: &JsString) -> Result<VaultQuery, AppError> {
    let budget_tokens = match input.get("budgetTokens") {
        Some(Value::Number(n)) if n.is_finite() => Some(n.floor().max(1.0)),
        _ => None,
    };
    Ok(VaultQuery {
        text: query.clone(),
        top_k: Some(top_k(input)?),
        budget_tokens,
        lang_filter: string_array(input.get("langFilter")).map(|langs| {
            langs
                .iter()
                .map(|lang| VaultFileLang::from(lang.to_string_lossy().as_str()))
                .collect()
        }),
        path_glob: text_of(input, "pathGlob")
            .map(trimmed)
            .filter(|glob| !glob.is_empty()),
        focus_files: string_array(input.get("focusFiles"))
            .map(|files| files.iter().map(JsString::to_string_lossy).collect()),
    })
}

/// sec-H3: the vaults to query, and the hint of a project without a vault. The third answer is
/// that an explicit id named no vault.
#[allow(clippy::type_complexity)]
fn targets(
    registry: &Rc<dyn VaultDirectory>,
    context: &ToolContext,
    vault_id: Option<&JsString>,
) -> Result<(Vec<Rc<dyn IVault>>, Option<&'static str>, bool), AppError> {
    if let Some(id) = vault_id {
        let vault = registry.resolve(id.to_string_lossy())?;
        let miss = vault.is_none();
        return Ok((vault.into_iter().collect(), None, miss));
    }
    let source = context.source_project_path.as_deref();
    let has_path = source.is_some_and(|path| !path.is_empty()) || !context.project_path.is_empty();
    if !has_path {
        return Ok((registry.list()?, None, false));
    }
    // sourceProjectPath first: under a workspace lease `projectPath` is the
    // lease directory, which no vault is registered against.
    let lookup = source.unwrap_or(&context.project_path).to_owned();
    let Some(project) = registry.resolve_vault_for_path(lookup.clone(), Some(lookup.clone()))?
    else {
        let all = registry.list()?;
        let hint = (!all.is_empty()).then_some(NO_PROJECT_VAULT_HINT);
        return Ok((all, hint, false));
    };
    // The project code vault plus the knowledge vaults rooted inside the project (sec-H2),
    // each id once.
    let knowledge = registry.list()?.into_iter().filter(|v| {
        v.kind() == VaultKind::Knowledge && is_vault_inside_project(&v.root_path(), &lookup)
    });
    let mut by_id: Vec<(String, Rc<dyn IVault>)> = vec![(project.id(), project)];
    for vault in knowledge {
        let id = vault.id();
        match by_id.iter_mut().find(|(known, _)| *known == id) {
            Some(slot) => slot.1 = vault,
            None => by_id.push((id, vault)),
        }
    }
    Ok((by_id.into_iter().map(|(_, v)| v).collect(), None, false))
}

/// `[id: reason; id: reason]` — the vaults whose query threw.
fn format_failed(failed: &[(String, String)]) -> String {
    let each: Vec<String> = failed
        .iter()
        .map(|(id, reason)| format!("{id}: {reason}"))
        .collect();
    format!("[{}]", each.join("; "))
}

/// The note for searched vaults whose first index is still running.
fn describe_indexing(ids: &[String]) -> Option<String> {
    (!ids.is_empty()).then(|| {
        format!(
            "indexing in progress for [{}] — results may be partial",
            ids.join(", ")
        )
    })
}

/// What a search says besides its hits.
struct Notes {
    failed: Vec<(String, String)>,
    indexing: Vec<String>,
    hint: Option<&'static str>,
}

impl Notes {
    /// An answer that shows no hit: `first`, then what the hits do not cover.
    fn reply(&self, first: JsString, started: f64) -> ToolExecutionResult {
        let mut lines = vec![first];
        if !self.failed.is_empty() {
            lines.push(
                format!(
                    "(not searched — query failed: {})",
                    format_failed(&self.failed)
                )
                .as_str()
                .into(),
            );
        }
        if let Some(note) = describe_indexing(&self.indexing) {
            lines.push(format!("({note})").as_str().into());
        }
        if let Some(hint) = self.hint {
            lines.push(format!("({hint})").as_str().into());
        }
        timed(
            join_with(&lines, "\n"),
            date_now() - started,
            Some(0.0),
            Vec::new(),
        )
    }
}

fn format_hits(
    hits: &[Hit],
    tokens_used: f64,
    truncated: bool,
    searched: &[String],
    notes: &Notes,
) -> Result<JsString, AppError> {
    let mut header = format!(
        "vault_search: {} hit(s), ~{} tok, searched=[{}]",
        hits.len(),
        number_to_string(tokens_used),
        searched.join(", ")
    );
    if !notes.failed.is_empty() {
        header.push_str(&format!(" failed={}", format_failed(&notes.failed)));
    }
    if truncated {
        header.push_str(" (truncated)");
    }
    if let Some(note) = describe_indexing(&notes.indexing) {
        header.push_str(&format!("\n({note})"));
    }
    if let Some(hint) = notes.hint {
        header.push_str(&format!("\n(hint: {hint})"));
    }
    let mut body = Vec::new();
    for (i, hit) in hits.iter().enumerate() {
        let cite = format!(
            "--- [{}] {}:{}-{} (vault={} source={} score={}) ---\n",
            i + 1,
            hit.file_path,
            number_to_string(hit.start_line),
            number_to_string(hit.end_line),
            hit.vault_id,
            hit.source,
            fixed(hit.score, 4)?
        );
        body.push(join(&[&cite.as_str().into(), &hit.content]));
    }
    Ok(join(&[
        &header.as_str().into(),
        &"\n\n".into(),
        &join_with(&body, "\n\n"),
    ]))
}

/// One vault's query, as the function `allSettled` maps over the targets.
async fn query_one(
    vault: Rc<dyn IVault>,
    query: VaultQuery,
) -> Result<(String, VaultQueryResult), AppError> {
    let asked = Rc::clone(&vault);
    let result = start(async move { asked.query(query).await }).await?;
    Ok((vault.id(), result))
}

/// `VaultSearchTool`. It relies on the context's registry alone.
#[derive(Default)]
pub struct VaultSearchTool;

impl VaultSearchTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for VaultSearchTool {
    fn name(&self) -> String {
        "vault_search".to_owned()
    }

    fn description(&self) -> String {
        "PRIMARY retrieval tool — semantic + FTS search across indexed vaults (Unity project, Strada self). \
         Always use this BEFORE `file_read` when looking for code, symbols, or documentation. \
         Only fall back to `file_read` when you need exact byte-level content or the vault has no results. \
         Returns ranked code chunks with file path and line range for precise citation."
            .to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"query":{"type":"string","description":"Free-text query (min 2 chars). Natural language or code tokens both work."},"vaultId":{"type":"string","description":"Restrict to a single vault id (e.g. 'self' for Strada's own source). Omit — or pass 'project' — to search this project's vault. A bare id without its kind prefix is accepted, and so is a framework vault's name ('Strada.Core', 'Strada.Modules', 'Strada.MCP')."},"topK":{"type":"number","description":"Max hits to return (default 8, max 32)."},"mode":{"type":"string","description":"Retrieval mode: 'semantic' | 'fts' | 'hybrid' (default 'hybrid')."},"budgetTokens":{"type":"number","description":"Maximum chunk token budget for the returned hits, across every vault searched."},"langFilter":{"type":"array","items":{"type":"string"},"description":"Restrict results by language, e.g. ['typescript', 'markdown']."},"pathGlob":{"type":"string","description":"Restrict results to a vault-relative glob, e.g. 'src/**/*.ts'."},"focusFiles":{"type":"array","items":{"type":"string"},"description":"Vault-relative files whose symbols seed graph/PPR reranking."}},"required":["query"]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let too_short = format!("Error: 'query' must be at least {MIN_QUERY_LEN} characters");
        let (registry, query) =
            match registry_and_query(&input, &context, MIN_QUERY_LEN, &too_short) {
                Ok(found) => found,
                Err(answer) => return Ok(answer),
            };

        let search = search_query(&input, &query)?;
        let top_k = search.top_k.unwrap_or(DEFAULT_TOP_K);
        let budget_tokens = search.budget_tokens;

        let mode = text_of(&input, "mode").map_or(Mode::Hybrid, |mode| {
            match to_lower_case(&mode.to_string_lossy()).as_str() {
                "semantic" => Mode::Semantic,
                "fts" => Mode::Fts,
                _ => Mode::Hybrid,
            }
        });

        // 'project' is what an agent reaches for when it means "this game's vault".
        let vault_id = text_of(&input, "vaultId")
            .filter(|id| to_lower_case(&trimmed(id).to_string_lossy()) != "project")
            .filter(|id| !id.is_empty());

        let (target_vaults, hint, explicit_miss) = targets(&registry, &context, vault_id)?;
        if target_vaults.is_empty() {
            let content = match vault_id {
                Some(id) => vault_not_found(id, &registry.ids()?),
                None => "no vaults registered".into(),
            };
            let mut answer = ok(content);
            answer.is_error = Some(explicit_miss);
            return Ok(answer);
        }

        let started = date_now();
        let per_vault = all(target_vaults
            .iter()
            .map(|v| start(query_one(Rc::clone(v), search.clone())))
            .collect())
        .await;

        // A vault that was not searched is named as failed, never as searched.
        let mut merged: Vec<Merged> = Vec::new();
        let mut searched: Vec<String> = Vec::new();
        let mut failed: Vec<(String, String)> = Vec::new();
        let mut raw_hits = 0_u32;
        let mut semantic_scored = 0_u32;
        let mut any_truncated = false;
        for (vault, settled) in target_vaults.iter().zip(&per_vault) {
            let (id, result) = match settled {
                Ok(value) => value,
                Err(error) => {
                    let id = vault.id();
                    let reason = error.message.clone();
                    let mut meta = Meta::new();
                    meta.insert("vaultId", id.as_str());
                    meta.insert("reason", reason.as_str());
                    meta.insert("query", query.clone());
                    get_logger_safe()
                        .warn("[vault_search] vault query failed", Some(meta))
                        .map_err(js_error)?;
                    failed.push((id, reason));
                    continue;
                }
            };
            searched.push(id.clone());
            any_truncated |= result.truncated;
            for hit in &result.hits {
                raw_hits += 1;
                if hit.scores.hnsw.is_some() {
                    semantic_scored += 1;
                }
                if let Some(projected) = project_hit(hit, id, mode)? {
                    let token_count = if hit.chunk.token_count.is_finite() {
                        hit.chunk.token_count
                    } else {
                        tokens_of(&projected.content)
                    };
                    merged.push(Merged {
                        hit: projected,
                        token_count,
                    });
                }
            }
        }
        sort_by(&mut merged, |a, b| b.hit.score - a.hit.score);
        let merged_length = merged.len();
        // Each vault packed its hits to the budget on its own: pack the merged list once more.
        let within_budget = match budget_tokens {
            Some(budget) => pack_by_budget(merged, budget, |m| m.token_count).kept,
            None => merged,
        };
        // `slice(0, topK)` drops the fraction; `topK` is within 1 and 32 here.
        let capped: Vec<Hit> = within_budget
            .into_iter()
            .take(top_k as usize)
            .map(|m| m.hit)
            .collect();

        // A vault still building its first index answers from what it has so far: say so.
        let mut indexing = Vec::new();
        for id in &searched {
            let state = registry.get_init_state(id.clone())?;
            if state.is_some_and(|state| state.status == VaultInitStatus::Indexing) {
                indexing.push(id.clone());
            }
        }

        let tokens_used = capped
            .iter()
            .fold(0.0, |acc, h| acc + tokens_of(&h.content));
        let truncated = merged_length > capped.len() || any_truncated;

        let notes = Notes {
            failed,
            indexing,
            hint,
        };

        if notes.failed.len() == target_vaults.len() {
            let mut answer = timed(
                join(&[
                    &"vault_search failed: no vault was searched for \"".into(),
                    &query,
                    &JsString::from(
                        format!(
                            "\" — every target rejected the query: {}",
                            format_failed(&notes.failed)
                        )
                        .as_str(),
                    ),
                ]),
                date_now() - started,
                Some(0.0),
                Vec::new(),
            );
            answer.is_error = Some(true);
            return Ok(answer);
        }

        // A channel that is switched off must say so instead of reporting an empty index.
        if mode == Mode::Semantic && semantic_scored == 0 {
            let searched = searched.join(", ");
            let evidence = if raw_hits > 0 {
                format!(
                    "{raw_hits} hit(s) came back from [{searched}] and none carried a semantic (hnsw) score, so the vector backend is not wired in this build"
                )
            } else {
                format!(
                    "no hit from [{searched}] carried a semantic (hnsw) score, which cannot be told apart from a disabled vector backend"
                )
            };
            let first = join(&[
                &"semantic retrieval unavailable for \"".into(),
                &query,
                &JsString::from(
                    format!("\": {evidence}. Re-run with mode='hybrid' or 'fts'.").as_str(),
                ),
            ]);
            return Ok(notes.reply(first, started));
        }

        if capped.is_empty() {
            let first = join(&[
                &"no vault hits for \"".into(),
                &query,
                &JsString::from(format!("\" across [{}]", searched.join(", ")).as_str()),
            ]);
            return Ok(notes.reply(first, started));
        }

        let content = format_hits(&capped, tokens_used, truncated, &searched, &notes)?;
        Ok(timed(
            content,
            date_now() - started,
            Some(capped.len() as f64),
            vec![
                ("truncated", Value::Bool(truncated)),
                ("tokensUsed", Value::Number(tokens_used)),
            ],
        ))
    }
}

impl ITool for VaultSearchTool {}
