//! `STRADA_API` as the generators read it.

use sb_contracts::AppError;
use sb_js::json::Value;
use sb_values::agents::context::strada_api_reference::strada_api;

use super::input::{string_of, thrown};

/// `STRADA_API.<group>.<key>`.
fn entry(group: &str, key: &str) -> Result<String, AppError> {
    let api = strada_api().map_err(thrown)?;
    let value = api.get(group).and_then(|g| g.get(key));
    Ok(string_of(value.unwrap_or(&Value::Undefined))?.to_string_lossy())
}

/// `STRADA_API.namespaces.<key>`.
pub(super) fn namespace_of(key: &str) -> Result<String, AppError> {
    entry("namespaces", key)
}

/// `STRADA_API.assemblyReferences.<key>`.
pub(super) fn assembly_reference(key: &str) -> Result<String, AppError> {
    entry("assemblyReferences", key)
}

/// `STRADA_API.baseClasses.systems`.
pub(super) fn system_base_classes() -> Result<Vec<String>, AppError> {
    let api = strada_api().map_err(thrown)?;
    let listed = api
        .get("baseClasses")
        .and_then(|g| g.get("systems"))
        .and_then(Value::as_array);
    listed
        .into_iter()
        .flatten()
        .map(|v| Ok(string_of(v)?.to_string_lossy()))
        .collect()
}
