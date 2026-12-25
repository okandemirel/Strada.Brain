//! The fields of the vault, external MCP servers, the campaign and Obsidian.

use sb_js::json::{Object, Value};
use sb_js::zod::{self, Schema};

use super::super::parse::bool_from_string;
use super::super::registry::mcp_server_entry_schema;
use crate::config::campaign_settings::schema_fields as campaign_schema_fields;

pub(super) fn fields() -> Vec<(&'static str, Schema)> {
    let mut out = Vec::new();
    out.extend([
        ("vault", vault()),
        (
            "mcpServers",
            zod::array(mcp_server_entry_schema()).default_value(Value::Array(Vec::new())),
        ),
    ]);
    out.extend(campaign_schema_fields());
    out.extend([("obsidian", obsidian())]);
    out
}

fn vault() -> Schema {
    let positive = || zod::coerce_number().int().positive();
    zod::object([
        ("enabled", bool_from_string(false)),
        // Sync reindex p95 target.
        ("writeHookBudgetMs", positive().default_value(200.0)),
        // Watcher drain interval.
        ("debounceMs", positive().default_value(800.0)),
        (
            "self",
            zod::object([("enabled", bool_from_string(true))])
                .prefault(Value::Object(Object::new())),
        ),
    ])
    .prefault(Value::Object(Object::new()))
}

fn obsidian() -> Schema {
    zod::object([
        ("enabled", bool_from_string(false)),
        (
            "apiUrl",
            zod::string().default_value("https://127.0.0.1:27124"),
        ),
        ("apiKey", zod::string().default_value("")),
        ("vaultPath", zod::string().default_value("")),
        ("certPath", zod::string().optional()),
    ])
    .prefault(Value::Object(Object::new()))
}
