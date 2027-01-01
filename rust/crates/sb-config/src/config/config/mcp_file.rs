//! The external MCP server list, a JSON file. Every failure returns an empty list and warns: a
//! malformed file costs the user their MCP tools, never the ability to start.

use std::fs::File;
use std::io::Read;

use sb_js::json::{self, Object, Value};
use sb_js::{DepthGuard, JsError, template_string};
use sb_log::node_fs;
use sb_log::runtime_paths::Env;

use super::loader::Host;
use super::paths::{absolute, exists, resolve_mcp_config_path};
use crate::config::config_schema::mcp_server_schema;
use crate::env_file::is_directory_refusal;

/// How deep `String(name)` of a nested array may go before it throws.
const NAME_DEPTH: usize = 4_400;

/// `readFileSync(path, "utf8")`, the error being Node's message.
fn read_text(path: &str, host: &Host) -> Result<String, String> {
    let at = absolute(path, host);
    let mut file = File::open(node_fs::named(&at)).map_err(|e| {
        if is_directory_refusal(&e, &at) {
            format!("{}, read", node_fs::reason(&node_fs::node_error("EISDIR")))
        } else {
            let at = format!("open '{path}'");
            format!("{}, {}", node_fs::reason(&e), node_fs::call(&at))
        }
    })?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|e| format!("{}, read", node_fs::reason(&e)))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Validates entry by entry and drops the bad ones, which are kept as the file wrote them.
fn keep(entries: Vec<Value>, path: &str, host: &Host) -> Result<Vec<Value>, JsError> {
    let mut good = Vec::new();
    for entry in entries {
        // The length check reads the `length` an object has, and a text it cannot make throws.
        for field in ["name", "command"] {
            if let Some(length) = entry
                .get(field)
                .and_then(Value::as_object)
                .and_then(|o| o.get("length"))
            {
                template_string(length, &mut DepthGuard::new(NAME_DEPTH))?;
            }
        }
        let issues = match mcp_server_schema().safe_parse(entry.clone()) {
            Ok(_) => {
                good.push(entry);
                continue;
            }
            Err(issues) => issues,
        };
        let name = match entry.as_object().and_then(|o| o.get("name")) {
            Some(name) => template_string(name, &mut DepthGuard::new(NAME_DEPTH))?,
            None => "(unnamed)".to_owned(),
        };
        let reasons: Vec<String> = (0..issues.issues().len())
            .map(|at| {
                let field = issues.path_of(at).to_string_lossy();
                let field = if field.is_empty() {
                    "(entry)".to_owned()
                } else {
                    field
                };
                let message = issues
                    .message_of(at)
                    .map(|m| m.to_string_lossy())
                    .unwrap_or_default();
                format!("{field}: {message}")
            })
            .collect();
        host.warn(&format!(
            "MCP server \"{name}\" in {path} is not a valid entry — skipping it ({})",
            reasons.join("; ")
        ));
    }
    Ok(good)
}

/// The entries of the object form, keyed by server name: `{ name, ...spec }`.
fn named(servers: &Object) -> Vec<Value> {
    servers
        .iter()
        .map(|(name, spec)| {
            let mut entry = Object::new();
            entry.insert("name", Value::String(name.clone()));
            if let Value::Object(spec) = spec {
                for (key, value) in spec.iter() {
                    entry.insert(key.clone(), value.clone());
                }
            }
            Value::Object(entry)
        })
        .collect()
}

/// The entries of the file, or `None` when it has neither accepted shape.
fn listed(parsed: &Value) -> Option<Vec<Value>> {
    match parsed {
        Value::Array(entries) => Some(entries.clone()),
        Value::Object(object) => match object.get("mcpServers")? {
            Value::Array(entries) => Some(entries.clone()),
            Value::Object(servers) => Some(named(servers)),
            _ => None,
        },
        _ => None,
    }
}

/// `loadMcpServers(env)`.
pub(super) fn load_mcp_servers(env: &Env, host: &Host) -> Vec<Value> {
    let path = resolve_mcp_config_path(env, host);
    if !exists(&path, host) {
        return Vec::new();
    }
    let read = read_text(&path, host)
        .and_then(|text| json::parse(&text).map_err(|e| e.message))
        .and_then(|parsed| match listed(&parsed) {
            Some(entries) => keep(entries, &path, host).map(Some).map_err(|e| e.message),
            None => Ok(None),
        });
    match read {
        Ok(Some(entries)) => entries,
        Ok(None) => {
            host.warn(&format!(
                "MCP config at {path} has an unrecognised shape — ignoring it"
            ));
            Vec::new()
        }
        Err(message) => {
            host.warn(&format!(
                "MCP config at {path} could not be read — ignoring it: {message}"
            ));
            Vec::new()
        }
    }
}
