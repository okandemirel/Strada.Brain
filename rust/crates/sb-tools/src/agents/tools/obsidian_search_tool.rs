//! `agents/tools/obsidian-search-tool.ts`: an Obsidian vault's own fuzzy search, with its local
//! index where the API fails.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::vault::vault_interface::{IVault, VaultQuery};
use sb_js::json::{Object, Value};
use sb_js::jsre::try_replace;
use sb_js::number::{number_to_string, to_fixed};
use sb_js::{JsString, Regex};
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_rt::start;

use super::js::{
    fail, join, join_with, js_error, ok, schema, to_js_string, trimmed, truthy, type_error,
};
use super::vault_shared::{if_there, obsidian_vaults, text_of};

/// `ObsidianSearchTool`.
pub struct ObsidianSearchTool {
    registry: VaultRegistry,
}

impl ObsidianSearchTool {
    pub fn new(registry: VaultRegistry) -> Self {
        Self { registry }
    }
}

/// `value.name`, which throws for `null` and `undefined`.
pub(super) fn property<'a>(value: &'a Value, name: &str) -> Result<&'a Value, AppError> {
    const UNDEFINED: &Value = &Value::Undefined;
    match value {
        Value::Undefined | Value::Null => {
            let of = if matches!(value, Value::Null) {
                "null"
            } else {
                "undefined"
            };
            Err(type_error(format!(
                "Cannot read properties of {of} (reading '{name}')"
            )))
        }
        Value::Object(object) => Ok(object.get(name).unwrap_or(UNDEFINED)),
        _ => Ok(UNDEFINED),
    }
}

/// The characters `for...of` gives of a string: a lone surrogate is one of its own.
pub(super) fn code_points(text: &JsString) -> Vec<JsString> {
    let units = text.units();
    let mut out = Vec::new();
    let mut at = 0;
    while at < units.len() {
        let paired = matches!(units.get(at), Some(0xD800..=0xDBFF))
            && matches!(units.get(at + 1), Some(0xDC00..=0xDFFF));
        let end = at + if paired { 2 } else { 1 };
        out.push(JsString::from_units(
            units.get(at..end).unwrap_or_default().to_vec(),
        ));
        at = end;
    }
    out
}

/// `number.toFixed(digits)` for one of the small constants the tools print with.
pub(super) fn fixed(number: f64, digits: u32) -> Result<String, AppError> {
    to_fixed(number, digits).map_err(js_error)
}

/// The lines of the API's answer, added to `results` one by one: what was added stays when a
/// later entry throws.
fn api_lines(id: &str, hits: &Value, results: &mut Vec<JsString>) -> Result<(), AppError> {
    let length = match hits {
        Value::Array(items) => Value::Number(items.len() as f64),
        Value::String(text) => Value::Number(text.len() as f64),
        other => property(other, "length")?.clone(),
    };
    if !truthy(Some(&length)) {
        return Ok(());
    }
    results.push(join(&[
        &JsString::from(format!("--- {id} (").as_str()),
        &to_js_string(&length)?,
        &" hits) ---".into(),
    ]));
    let characters;
    let entries: Vec<&Value> = match hits {
        Value::Array(items) => items.iter().collect(),
        Value::String(text) => {
            characters = code_points(text)
                .into_iter()
                .map(Value::String)
                .collect::<Vec<_>>();
            characters.iter().collect()
        }
        _ => return Err(type_error("hits is not iterable")),
    };
    for hit in entries {
        let filename = to_js_string(property(hit, "filename")?)?;
        let score = match property(hit, "score")? {
            Value::Number(score) => fixed(*score, 3)?,
            missing @ (Value::Null | Value::Undefined) => {
                return property(missing, "toFixed").map(drop);
            }
            _ => return Err(type_error("h.score.toFixed is not a function")),
        };
        results.push(join(&[
            &"  ".into(),
            &filename,
            &JsString::from(format!(" (score={score})").as_str()),
        ]));
        let matches: Vec<JsString> = match property(hit, "matches")? {
            Value::Array(items) => items
                .iter()
                .take(3)
                .map(to_js_string)
                .collect::<Result<_, _>>()?,
            Value::String(text) => code_points(&text.substring(0, Some(3))),
            missing @ (Value::Null | Value::Undefined) => {
                return property(missing, "slice").map(drop);
            }
            _ => {
                return Err(type_error(
                    "h.matches.slice is not a function or its return value is not iterable",
                ));
            }
        };
        for found in matches {
            results.push(join(&[&"    - ".into(), &found]));
        }
    }
    Ok(())
}

/// The lines of the local index's answer.
async fn fallback_lines(
    vault: &Rc<dyn IVault>,
    query: &JsString,
    error: &AppError,
    results: &mut Vec<JsString>,
) -> Result<(), AppError> {
    let id = vault.id();
    let asked = Rc::clone(vault);
    let wanted = VaultQuery {
        text: query.clone(),
        top_k: Some(10.0),
        ..VaultQuery::default()
    };
    let fallback = start(async move { asked.query(wanted).await }).await?;
    let error = &error.message;
    if fallback.hits.is_empty() {
        results.push(
            format!("--- {id} (error: {error}; local fallback had no hits) ---")
                .as_str()
                .into(),
        );
        return Ok(());
    }
    results.push(
        format!("--- {id} (local fallback after Obsidian API error: {error}) ---")
            .as_str()
            .into(),
    );
    let mut spaces = Regex::new(r"\s+", "g").map_err(js_error)?;
    for hit in fallback.hits.iter().take(10) {
        let chunk = &hit.chunk;
        results.push(
            format!(
                "  {}:{}-{} (score={})",
                chunk.path,
                number_to_string(chunk.start_line),
                number_to_string(chunk.end_line),
                fixed(hit.scores.rrf, 3)?
            )
            .as_str()
            .into(),
        );
        let head = chunk.content.substring(0, Some(160));
        let line = try_replace(head.units(), spaces.engine(), &[u16::from(b' ')])
            .map_err(|error| AppError::new(error.message))?;
        results.push(join(&[&"    - ".into(), &JsString::from_units(line)]));
    }
    Ok(())
}

#[async_trait::async_trait(?Send)]
impl IToolBase for ObsidianSearchTool {
    fn name(&self) -> String {
        "obsidian_search".to_owned()
    }

    fn description(&self) -> String {
        "Search an Obsidian vault using Obsidian's built-in fuzzy search. \
         Returns ranked filenames with match snippets. \
         Requires an obsidian vault to be registered and the Obsidian Local REST API plugin to be active."
            .to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"query":{"type":"string","description":"Free-text search query (min 2 chars)."},"vaultId":{"type":"string","description":"Obsidian vault ID. Omit to use the project's default vault."}},"required":["query"]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let query = text_of(&input, "query").map_or_else(|| "".into(), trimmed);
        if query.len() < 2 {
            return Ok(fail("Error: 'query' must be at least 2 characters"));
        }
        let vaults = match obsidian_vaults(&self.registry, &input) {
            Ok(vaults) => vaults,
            Err(answer) => return Ok(answer),
        };

        let mut results: Vec<JsString> = Vec::new();
        for vault in vaults {
            let asked = Rc::clone(&vault);
            let wanted = query.clone();
            let call = start(async move {
                match asked.search_obsidian(&wanted) {
                    Some(call) => Some(call.await),
                    None => None,
                }
            });
            let answered = if_there(call)
                .await
                .unwrap_or_else(|| Err(type_error("vault.searchObsidian is not a function")));
            let tried = answered.and_then(|hits| api_lines(&vault.id(), &hits, &mut results));
            let Err(error) = tried else {
                continue;
            };
            if let Err(second) = fallback_lines(&vault, &query, &error, &mut results).await {
                results.push(
                    format!(
                        "--- {} (error: {}; local fallback failed: {}) ---",
                        vault.id(),
                        error.message,
                        second.message
                    )
                    .as_str()
                    .into(),
                );
            }
        }

        if results.is_empty() {
            return Ok(ok(join(&[
                &"no obsidian hits for \"".into(),
                &query,
                &"\"".into(),
            ])));
        }
        Ok(ok(join_with(&results, "\n")))
    }
}

impl ITool for ObsidianSearchTool {}
