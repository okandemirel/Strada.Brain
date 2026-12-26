//! `agents/tools/vault-graph-explore-tool.ts`.

use std::collections::HashSet;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::traits::VaultDirectory;
use sb_contracts::vault::vault_interface::{IVault, VaultQuery};
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify_pretty};
use sb_js::number::number_to_string;
use sb_rt::{date_now, start};

use super::js::{fail, join, js_error, schema, truthy, type_error};
use super::obsidian_search_tool::{code_points, property};
use super::vault_not_found::vault_not_found;
use super::vault_shared::{registry_and_query, text_of, timed};

const DEFAULT_TOP_K: f64 = 5.0;

/// A JavaScript value as a `Set` tells it apart: objects by identity, `0` and `-0` as one.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Undefined,
    Null,
    Bool(bool),
    Number(u64),
    Text(Vec<u16>),
    /// Where the value lies in the parsed canvas.
    Object(usize),
}

fn key(value: &Value) -> Key {
    match value {
        Value::Undefined => Key::Undefined,
        Value::Null => Key::Null,
        Value::Bool(b) => Key::Bool(*b),
        Value::Number(n) if n.is_nan() => Key::Number(f64::NAN.to_bits()),
        Value::Number(n) => Key::Number((n + 0.0).to_bits()),
        Value::String(s) => Key::Text(s.units().to_vec()),
        Value::Array(_) | Value::Object(_) => Key::Object(std::ptr::from_ref(value) as usize),
    }
}

/// What `for (const x of value ?? [])` walks, a missing value as nothing.
enum Walked<'a> {
    Items(&'a [Value]),
    Characters(Vec<Value>),
}

impl Walked<'_> {
    fn items(&self) -> &[Value] {
        match self {
            Walked::Items(items) => items,
            Walked::Characters(items) => items,
        }
    }
}

/// `canvas.edges ?? []`, as a loop walks it.
fn walked_edges(edges: &Value) -> Result<Walked<'_>, AppError> {
    let what = match edges {
        Value::Undefined | Value::Null => return Ok(Walked::Items(&[])),
        Value::Array(items) => return Ok(Walked::Items(items)),
        Value::String(text) => {
            return Ok(Walked::Characters(
                code_points(text).into_iter().map(Value::String).collect(),
            ));
        }
        Value::Number(n) => format!("number {}", number_to_string(*n)),
        Value::Bool(b) => format!("boolean {b}"),
        Value::Object(_) => "object".to_owned(),
    };
    Err(type_error(format!(
        "{what} is not iterable (cannot read property Symbol(Symbol.iterator))"
    )))
}

/// The 1-degree neighbourhood of the nodes the hits name in one canvas, `None` when there is
/// none.
fn subgraph(
    vault_id: String,
    canvas: &Value,
    focus: &HashSet<Vec<u16>>,
) -> Result<Option<Value>, AppError> {
    // `!canvas?.nodes?.length`.
    if matches!(canvas, Value::Undefined | Value::Null) {
        return Ok(None);
    }
    let nodes = property(canvas, "nodes")?;
    let has_length = match nodes {
        Value::Array(items) => !items.is_empty(),
        Value::String(text) => !text.is_empty(),
        Value::Object(object) => truthy(object.get("length")),
        _ => false,
    };
    if !has_length {
        return Ok(None);
    }
    let nodes: &[Value] = match nodes {
        Value::Array(items) => items,
        // No character of a text has an id or a file.
        Value::String(_) => return Ok(None),
        _ => return Err(type_error("canvas.nodes is not iterable")),
    };

    let focused = |value: &Value| match value {
        Value::String(text) => !text.is_empty() && focus.contains(text.units()),
        _ => false,
    };
    let mut seeds: Vec<&Value> = Vec::new();
    let mut seed_ids: HashSet<Key> = HashSet::new();
    for node in nodes {
        let file = property(node, "file")?;
        let id = property(node, "id")?;
        if (focused(file) || focused(id)) && seed_ids.insert(key(id)) {
            seeds.push(id);
        }
    }
    if seeds.is_empty() {
        return Ok(None);
    }

    let edges = property(canvas, "edges")?;
    let mut visited = seed_ids.clone();
    for edge in walked_edges(edges)?.items() {
        let from = key(property(edge, "fromNode")?);
        let to = key(property(edge, "toNode")?);
        if seed_ids.contains(&from) && !visited.contains(&to) {
            visited.insert(to.clone());
        }
        if seed_ids.contains(&to) && !visited.contains(&from) {
            visited.insert(from);
        }
    }

    let mut kept_nodes = Vec::new();
    for node in nodes {
        if visited.contains(&key(property(node, "id")?)) {
            kept_nodes.push(node.clone());
        }
    }
    let all_edges: &[Value] = match edges {
        Value::Undefined | Value::Null => &[],
        Value::Array(items) => items,
        _ => return Err(type_error("(canvas.edges ?? []).filter is not a function")),
    };
    let mut kept_edges = Vec::new();
    for edge in all_edges {
        if visited.contains(&key(property(edge, "fromNode")?))
            && visited.contains(&key(property(edge, "toNode")?))
        {
            kept_edges.push(edge.clone());
        }
    }

    let mut result = Object::new();
    result.insert("vaultId", Value::String(vault_id.as_str().into()));
    result.insert(
        "seedNodes",
        Value::Array(seeds.into_iter().cloned().collect()),
    );
    result.insert("nodes", Value::Array(kept_nodes));
    result.insert("edges", Value::Array(kept_edges));
    Ok(Some(Value::Object(result)))
}

/// The vaults to explore.
fn targets(
    registry: &Rc<dyn VaultDirectory>,
    context: &ToolContext,
    vault_id: Option<&JsString>,
) -> Result<Vec<Rc<dyn IVault>>, AppError> {
    if let Some(id) = vault_id {
        return Ok(registry
            .resolve(id.to_string_lossy())?
            .into_iter()
            .collect());
    }
    let lookup = context
        .source_project_path
        .as_deref()
        .filter(|path| !path.is_empty())
        .unwrap_or(&context.project_path);
    if lookup.is_empty() {
        return registry.list();
    }
    // The lease directory owns no vault, so resolving on it fell back to
    // exploring every vault, Strada.Brain's own source included.
    match registry.resolve_vault_for_path(lookup.to_owned(), Some(lookup.to_owned()))? {
        Some(project) => Ok(vec![project]),
        None => registry.list(),
    }
}

/// `VaultGraphExploreTool`.
#[derive(Default)]
pub struct VaultGraphExploreTool;

impl VaultGraphExploreTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for VaultGraphExploreTool {
    fn name(&self) -> String {
        "vault_graph_explore".to_owned()
    }

    fn description(&self) -> String {
        "Explore the vault knowledge graph around a natural-language query. \
         Performs semantic search, locates the matching nodes in the vault graph, \
         and returns a 1-degree neighbourhood subgraph (nodes + edges). \
         Use this when the user asks about relationships, dependencies, or wants to \
         \"show everything related to X\". Prefer this over `file_read` for discovery tasks."
            .to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"query":{"type":"string","description":"Natural language query (e.g. \"Player movement logic\")."},"vaultId":{"type":"string","description":"Restrict to a single vault id. Omit to search the project vault."}},"required":["query"]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let (registry, query) =
            match registry_and_query(&input, &context, 1, "Error: 'query' is required") {
                Ok(found) => found,
                Err(answer) => return Ok(answer),
            };

        let vault_id = text_of(&input, "vaultId").filter(|id| !id.is_empty());
        let target_vaults = targets(&registry, &context, vault_id)?;
        if target_vaults.is_empty() {
            return Ok(fail(match vault_id {
                Some(id) => vault_not_found(id, &registry.ids()?),
                None => "no vaults registered".into(),
            }));
        }

        let started = date_now();
        let mut results: Vec<Value> = Vec::new();

        for vault in target_vaults {
            let asked = Rc::clone(&vault);
            let wanted = VaultQuery {
                text: query.clone(),
                top_k: Some(DEFAULT_TOP_K),
                ..VaultQuery::default()
            };
            let found = start(async move { asked.query(wanted).await }).await?;
            if found.hits.is_empty() {
                continue;
            }

            // `await vault.readCanvas?.()` takes its turn with or without the method.
            let read = Rc::clone(&vault);
            let canvas = start(async move {
                match read.read_canvas() {
                    Some(call) => call.await.map(Some),
                    None => Ok(None),
                }
            })
            .await?;
            let Some(canvas) = canvas else {
                continue;
            };

            let focus: HashSet<Vec<u16>> = found
                .hits
                .iter()
                .map(|h| h.chunk.path.encode_utf16().collect())
                .collect();
            if let Some(result) = subgraph(vault.id(), &canvas, &focus)? {
                results.push(result);
            }
        }

        if results.is_empty() {
            return Ok(timed(
                join(&[
                    &"no graph context found for \"".into(),
                    &query,
                    &"\"".into(),
                ]),
                date_now() - started,
                None,
                Vec::new(),
            ));
        }

        let explored = results.len() as f64;
        let mut answer = Object::new();
        answer.insert("query", Value::String(query));
        answer.insert("results", Value::Array(results));
        let content = stringify_pretty(&Value::Object(answer), "  ").map_err(js_error)?;
        Ok(timed(
            content.as_str(),
            date_now() - started,
            None,
            vec![("vaultsExplored", Value::Number(explored))],
        ))
    }
}

impl ITool for VaultGraphExploreTool {}
