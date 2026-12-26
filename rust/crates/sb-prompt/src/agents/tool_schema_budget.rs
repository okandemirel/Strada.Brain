//! `agents/tool-schema-budget.ts`: what the tool schemas cost per turn, measured.

use sb_contracts::agents::providers::provider_core_interface::ToolDefinition;
use sb_js::JsError;
use sb_js::json::{Object, Value, stringify};

#[derive(Clone, Debug, PartialEq)]
pub struct ToolSchemaSize {
    pub name: String,
    pub chars: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolSchemaBudget {
    pub tools: f64,
    pub total_chars: f64,
    /// Largest first, at most `top`.
    pub largest: Vec<ToolSchemaSize>,
    /// Share of `total_chars` carried by `largest`, 0-1.
    pub largest_share: f64,
}

/// JSON length of one definition as the provider sees it.
pub fn tool_schema_chars(definition: &ToolDefinition) -> Result<f64, JsError> {
    let mut seen = Object::new();
    seen.insert("name", Value::from(definition.name.as_str()));
    seen.insert("description", Value::from(definition.description.as_str()));
    seen.insert(
        "input_schema",
        Value::Object(definition.input_schema.clone()),
    );
    let text = stringify(&Value::Object(seen))?;
    Ok(sb_js::len16(&text) as f64)
}

pub fn summarize_tool_schema_sizes(
    definitions: &[ToolDefinition],
    top: Option<usize>,
) -> Result<ToolSchemaBudget, JsError> {
    let sizes = definitions
        .iter()
        .map(|d| {
            Ok(ToolSchemaSize {
                name: d.name.clone(),
                chars: tool_schema_chars(d)?,
            })
        })
        .collect::<Result<Vec<_>, JsError>>()?;
    let total_chars = sizes.iter().fold(0.0, |sum, s| sum + s.chars);
    let mut largest = sizes.clone();
    largest.sort_by(|a, b| b.chars.total_cmp(&a.chars));
    largest.truncate(top.unwrap_or(10));
    let largest_chars = largest.iter().fold(0.0, |sum, s| sum + s.chars);
    Ok(ToolSchemaBudget {
        tools: sizes.len() as f64,
        total_chars,
        largest,
        largest_share: if total_chars > 0.0 {
            largest_chars / total_chars
        } else {
            0.0
        },
    })
}
