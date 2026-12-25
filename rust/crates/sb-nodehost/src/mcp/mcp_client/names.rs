//! Tool names, namespaced per server and held to what providers accept for function names.

use std::collections::HashSet;

use sha2::{Digest, Sha256};

/// Providers reject function names longer than this.
const MAX_TOOL_NAME_LENGTH: usize = 64;

/// `/[^a-zA-Z0-9_-]/g`, unit by unit: a character outside the BMP becomes two underscores.
fn sanitize(part: &str) -> String {
    part.encode_utf16()
        .map(|unit| match u8::try_from(unit) {
            Ok(b) if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' => char::from(b),
            _ => '_',
        })
        .collect()
}

#[allow(clippy::disallowed_methods)] // lengths of bytes, or of ASCII
fn with_name_hash(name: &str, server: &str, tool: &str) -> String {
    let digest = Sha256::digest(format!("{server}\0{tool}").as_bytes());
    let suffix: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
    // The name is ASCII after sanitizing.
    let keep = name.len().min(MAX_TOOL_NAME_LENGTH - suffix.len() - 1);
    format!("{}_{suffix}", name.get(..keep).unwrap_or(name))
}

#[allow(clippy::disallowed_methods)] // lengths of bytes, or of ASCII
pub fn namespaced_tool_name(server: &str, tool: &str) -> String {
    let name = format!("mcp__{}__{}", sanitize(server), sanitize(tool));
    if name.len() <= MAX_TOOL_NAME_LENGTH {
        name
    } else {
        with_name_hash(&name, server, tool)
    }
}

/// The names for one server's tools, unique within the server.
pub fn namespaced_tool_names(server: &str, tools: &[String]) -> Vec<String> {
    let mut used = HashSet::new();
    tools
        .iter()
        .map(|tool| {
            let mut name = namespaced_tool_name(server, tool);
            if used.contains(&name) {
                name = with_name_hash(&name, server, tool);
            }
            used.insert(name.clone());
            name
        })
        .collect()
}
