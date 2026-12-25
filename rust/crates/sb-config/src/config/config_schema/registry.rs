//! The two schemas the app declares once and keeps.

use std::sync::LazyLock;

use sb_js::json::{Object, Value};
use sb_js::zod::{self, Schema};

use super::parse::bool_from_json;
use super::{schema, validate};

/// `mcpServerEntrySchema`: one external MCP server entry, on its own so a bad one can be dropped.
pub fn mcp_server_entry_schema() -> Schema {
    zod::object([
        ("name", zod::string().min(1)),
        ("command", zod::string().min(1)),
        (
            "args",
            zod::array(zod::string()).default_value(Value::Array(Vec::new())),
        ),
        (
            "env",
            zod::record(zod::string(), zod::string()).default_value(Value::Object(Object::new())),
        ),
        (
            "startupTimeoutMs",
            zod::coerce_number()
                .int()
                .positive()
                .default_value(30_000.0),
        ),
        ("enabled", bool_from_json(true)),
        // Cline and Roo mark an entry off with `"disabled": true`. Off anywhere wins.
        ("disabled", bool_from_json(false)),
    ])
    .transform(|entry, _| {
        let Some(mut entry) = entry.as_object().cloned() else {
            return entry;
        };
        let disabled = entry.remove("disabled") == Some(Value::Bool(true));
        let enabled = entry.get("enabled") == Some(&Value::Bool(true));
        entry.insert("enabled", Value::Bool(enabled && !disabled));
        Value::Object(entry)
    })
}

/// The entry schema, built once.
pub fn mcp_server_schema() -> &'static Schema {
    static SCHEMA: LazyLock<Schema> = LazyLock::new(mcp_server_entry_schema);
    &SCHEMA
}

/// `configSchema`.
pub fn config_schema() -> &'static Schema {
    static SCHEMA: LazyLock<Schema> =
        LazyLock::new(|| zod::object(schema::fields()).super_refine(validate::super_refine));
    &SCHEMA
}
