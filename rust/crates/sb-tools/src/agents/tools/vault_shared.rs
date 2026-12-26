//! What the vault and Obsidian tools say and do the same way.

use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::{
    ToolContext, ToolExecutionResult, ToolResultMetadata,
};
use sb_contracts::traits::VaultDirectory;
use sb_contracts::vault::vault_interface::{IVault, VaultKind};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_rt::Task;

use super::js::{fail, join, ok, trimmed};

/// sec-M5: hard cap on user-supplied query text. Matches dashboard route.
const MAX_QUERY_LEN: i64 = 4096;

/// A result with the time it took, and whatever else its metadata names after it.
pub fn timed(
    content: impl Into<JsString>,
    execution_time_ms: f64,
    items_affected: Option<f64>,
    extra: Vec<(&str, Value)>,
) -> ToolExecutionResult {
    let mut rest = Object::new();
    for (key, value) in extra {
        rest.insert(key, value);
    }
    let mut result = ok(content);
    result.metadata = Some(ToolResultMetadata {
        execution_time_ms: Some(execution_time_ms),
        items_affected,
        files_affected: None,
        extra: rest,
    });
    result
}

/// The answer of a tool that was given no registry: not an error.
pub fn unavailable() -> ToolExecutionResult {
    timed(
        "vault unavailable: no vault registry attached to this session",
        0.0,
        None,
        Vec::new(),
    )
}

/// The registry and the query a retrieval tool starts from: the context's registry, then the
/// trimmed `query` of at least `min_length` code units, cut to the cap. `Err` is the answer.
#[allow(clippy::result_large_err)]
pub fn registry_and_query(
    input: &Object,
    context: &ToolContext,
    min_length: usize,
    too_short: &str,
) -> Result<(Rc<dyn VaultDirectory>, JsString), ToolExecutionResult> {
    let Some(registry) = context.vault_registry.clone() else {
        return Err(unavailable());
    };
    let raw = match input.get("query") {
        Some(Value::String(text)) => trimmed(text),
        _ => JsString::from(""),
    };
    if raw.len() < min_length {
        return Err(fail(too_short));
    }
    Ok((registry, raw.substring(0, Some(MAX_QUERY_LEN))))
}

/// `typeof input[name] === 'string'`.
pub fn text_of<'a>(input: &'a Object, name: &str) -> Option<&'a JsString> {
    match input.get(name) {
        Some(Value::String(text)) => Some(text),
        _ => None,
    }
}

/// The vaults an Obsidian tool works on: the named one, else every Obsidian vault. `Err` is the
/// answer when there is none.
#[allow(clippy::result_large_err)]
pub fn obsidian_vaults(
    registry: &VaultRegistry,
    input: &Object,
) -> Result<Vec<Rc<dyn IVault>>, ToolExecutionResult> {
    let vault_id = text_of(input, "vaultId").filter(|id| !id.is_empty());
    let target: Vec<Rc<dyn IVault>> = match vault_id {
        Some(id) => registry.get(&id.to_string_lossy()).into_iter().collect(),
        None => registry
            .registered()
            .into_iter()
            .filter(|v| v.kind() == VaultKind::Obsidian)
            .collect(),
    };
    if !target.is_empty() {
        return Ok(target);
    }
    Err(match vault_id {
        Some(id) => fail(join(&[&JsString::from("vault not found: "), id])),
        None => fail(
            "no obsidian vaults registered. Register one with /vault init or enable obsidian in setup.",
        ),
    })
}

/// The answer of a method a vault may lack, `None` for one that lacks it, without a turn of the
/// queue in that case: the original asks for the method before it awaits the call. The task is
/// `start`ed around the call, so it is settled at once when there is no method.
pub async fn if_there<T: Clone + 'static>(call: Task<Option<T>>) -> Option<T> {
    if let Some(None) = call.peek() {
        return None;
    }
    call.await
}
