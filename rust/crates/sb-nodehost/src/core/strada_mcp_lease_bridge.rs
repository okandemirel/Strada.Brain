//! `core/strada-mcp-lease-bridge.ts`: bridge tools talk to the Unity Editor, which has one
//! project open, and a leased run works in a copy of it.

use sb_values::agents::autonomy::constants::OTHER_TREE_NOTE_PREFIX;

use super::strada_mcp_project_boundary::path_key;

const REFUSED: &str =
    "Unity bridge unavailable to this run: the Editor has another copy of the project open";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LeasedBridgeRuling {
    Refuse(String),
    Offline,
    Note(String),
}

/// What Strada.MCP declares about a tool, as far as the ruling reads it.
#[derive(Clone, Copy, Debug, Default)]
pub struct LeaseDeclaration {
    pub requires_bridge: bool,
    pub read_only: bool,
    /// How many bridge methods it lists.
    pub required_bridge_methods: usize,
}

/// Judged from what Strada.MCP declares about the tool, never from its name. `None` when nothing
/// changes: no Editor involved, no lease, or the Editor has the lease open.
pub fn rule_on_leased_bridge_call(
    name: &str,
    declared: LeaseDeclaration,
    project_path: &str,
    source_project_path: Option<&str>,
    editor_project: Option<&str>,
) -> Option<LeasedBridgeRuling> {
    let needs_editor = declared.requires_bridge;
    let answers_from_files = !needs_editor && declared.required_bridge_methods > 0;
    if !needs_editor && !answers_from_files {
        return None;
    }
    let source = source_project_path.filter(|s| !s.is_empty())?;
    if project_path.is_empty() {
        return None;
    }
    let own = path_key(project_path);
    let open = editor_project.unwrap_or(source);
    if path_key(source) == own || path_key(open) == own {
        return None;
    }
    if answers_from_files {
        return Some(LeasedBridgeRuling::Offline);
    }
    if !declared.read_only {
        return Some(LeasedBridgeRuling::Refuse(format!(
            "{REFUSED} ({open}), so {name} would act outside this run's work ({project_path}). \
             Edit the files of this run's project instead; unity_verify_change measures them without the Editor."
        )));
    }
    Some(LeasedBridgeRuling::Note(format!(
        "{OTHER_TREE_NOTE_PREFIX} ({open}); this run's own edits are not in it. \
         unity_verify_change measures this run's copy.]"
    )))
}

/// One entry of a node's tool trace.
#[derive(Clone, Copy, Debug)]
pub struct TracedCall<'a> {
    pub tool_name: &'a str,
    pub success: bool,
    pub summary: Option<&'a str>,
}

/// Whether a node's trace shows `tool` refused this way: asking the node for it again cannot
/// succeed. The reason, when it does.
pub fn leased_bridge_refusal(tool: &str, trace: &[TracedCall<'_>]) -> Option<&'static str> {
    let refused = trace.iter().any(|t| {
        t.tool_name == tool && !t.success && t.summary.is_some_and(|s| s.contains(REFUSED))
    });
    refused.then_some("the Unity Editor has another copy of the project open")
}
