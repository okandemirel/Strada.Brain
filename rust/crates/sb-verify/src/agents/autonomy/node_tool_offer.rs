//! `agents/autonomy/node-tool-offer.ts`: which tools a plan node's worker is offered.

use std::collections::HashSet;

pub const NODE_SCOPE_MARKER: &str = "## Scope of this node";

/// Tools every node may need regardless of what its task names.
pub const NODE_CORE_TOOLS: &[&str] = &[
    "file_read",
    "file_write",
    "file_edit",
    "file_delete",
    "file_rename",
    "list_directory",
    "glob_search",
    "grep_search",
    "code_search_rag",
    "vault_search",
    "csharp_symbol_search",
    "csharp_symbol_references",
    "csharp_parse",
    "shell_exec",
    "batch_execute",
    "git_status",
    "git_diff",
    "git_log",
    "git_commit",
    "unity_verify_change",
    "unity_compile_status",
    "unity_console_analyze",
    "unity_delivery_measure",
    "unity_playmode_verify",
    "unity_playthrough",
    "unity_scene_analyze",
    "unity_prefab_analyze",
    "project_health",
    "strada_create_module",
    "strada_create_system",
    "strada_create_component",
    "strada_create_mediator",
    "strada_create_service",
    "strada_create_controller",
    "strada_create_model",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeToolOffer<T> {
    pub offered: Vec<T>,
    /// Names the node text mentions verbatim, in order of appearance.
    pub named: Vec<String>,
    pub withheld: usize,
    /// False when the text named no tool and the whole offer was kept.
    pub narrowed: bool,
}

pub fn is_node_scoped_task(task_text: &str) -> bool {
    task_text.contains(NODE_SCOPE_MARKER)
}

/// `unity_generate_sprite` gives `unity_generate_`; a shorter name has no family.
fn family_of(name: &str) -> Option<String> {
    let parts: Vec<&str> = name.split('_').collect();
    match parts.as_slice() {
        [first, second, _, ..] => Some(format!("{first}_{second}_")),
        _ => None,
    }
}

fn is_identifier_byte(byte: Option<u8>) -> bool {
    byte.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub fn select_node_tools<T: Clone>(
    node_text: &str,
    tools: &[T],
    name_of: impl Fn(&T) -> &str,
) -> NodeToolOffer<T> {
    let mut named: Vec<(usize, String)> = Vec::new();
    for tool in tools {
        let name = name_of(tool);
        let Some(at) = node_text.find(name) else {
            continue;
        };
        let before = node_text.as_bytes().get(..at).and_then(<[u8]>::last);
        let after = node_text
            .get(at..)
            .and_then(|tail| tail.strip_prefix(name))
            .and_then(|rest| rest.bytes().next());
        // A whole identifier, not a piece of a longer one.
        if is_identifier_byte(before.copied()) || is_identifier_byte(after) {
            continue;
        }
        named.push((at, name.to_owned()));
    }
    named.sort_by_key(|(at, _)| *at);
    let named: Vec<String> = named.into_iter().map(|(_, name)| name).collect();
    if named.is_empty() {
        return NodeToolOffer {
            offered: tools.to_vec(),
            named,
            withheld: 0,
            narrowed: false,
        };
    }
    let families: HashSet<String> = named.iter().filter_map(|n| family_of(n)).collect();
    let mut keep: HashSet<&str> = named.iter().map(String::as_str).collect();
    for tool in tools {
        let name = name_of(tool);
        if NODE_CORE_TOOLS.contains(&name) || family_of(name).is_some_and(|f| families.contains(&f))
        {
            keep.insert(name);
        }
    }
    let offered: Vec<T> = tools
        .iter()
        .filter(|t| keep.contains(name_of(t)))
        .cloned()
        .collect();
    let withheld = tools.len() - offered.len();
    NodeToolOffer {
        offered,
        named,
        withheld,
        narrowed: true,
    }
}
