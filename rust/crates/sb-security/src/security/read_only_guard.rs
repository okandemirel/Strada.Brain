//! `src/security/read-only-guard.ts`: what may run in read-only mode.

use sb_js::{to_lower_case, trim};

/// The tools the name list blocks.
pub const WRITE_TOOLS: &[&str] = &[
    "file_write",
    "file_edit",
    "file_delete",
    "file_rename",
    "file_delete_directory",
    "git_commit",
    "git_push",
    "git_branch",
    "git_stash",
    "git_reset",
    "git_checkout",
    "git_merge",
    "git_rebase",
    "shell_exec",
    "strada_create_module",
    "strada_create_component",
    "strada_create_mediator",
    "strada_create_system",
    "dotnet_add_package",
    "dotnet_remove_package",
    "dotnet_new",
    // They write bin/, obj/ and the NuGet cache.
    "dotnet_build",
    "dotnet_test",
];

pub const READ_TOOLS: &[&str] = &[
    "file_read",
    "file_search",
    "file_list",
    "file_exists",
    "file_grep",
    "code_search",
    "code_find_references",
    "code_find_usages",
    "git_status",
    "git_branch_list",
    "git_log",
    "git_diff",
    "git_show",
    "dotnet_list_packages",
    "analyze_project",
    "analyze_code_quality",
    "strada_analyze_project",
    "memory_search",
    "memory_recall",
    "rag_search",
];

const GENERIC_SUGGESTION: &str = "Use read-only tools to explore the codebase.";

fn suggestion(tool: &str) -> &'static str {
    match tool {
        "file_write" => "Use 'file_read' to examine existing files instead.",
        "file_edit" => "Use 'file_read' to view file contents instead.",
        "file_delete" => "File deletion is not available in read-only mode.",
        "file_rename" => "Use 'file_read' or 'code_search' to explore the codebase.",
        "file_delete_directory" => "Directory deletion is not available in read-only mode.",
        "git_commit" => "Use 'git_status' or 'git_diff' to review changes instead.",
        "git_push" => "Use 'git_log' to view commit history instead.",
        "git_branch" => {
            "Use 'git_branch_list' to list branches, or 'git_status' for the current one; creating or switching branches is disabled in read-only mode."
        }
        "git_stash" => "Stashing is not available in read-only mode.",
        "shell_exec" => {
            "Shell commands are disabled in read-only mode. Use built-in read tools instead."
        }
        "dotnet_build" => {
            "Builds write bin/ and obj/ and are disabled in read-only mode. Use 'analyze_project' or 'code_search' instead."
        }
        "dotnet_test" => {
            "Test runs write bin/ and obj/ and are disabled in read-only mode. Use 'code_search' to review the tests instead."
        }
        "strada_create_module" => {
            "Code generation is disabled in read-only mode. Use analysis tools to explore existing modules."
        }
        "strada_create_component" => {
            "Code generation is disabled in read-only mode. Use analysis tools to explore existing components."
        }
        "strada_create_mediator" => {
            "Code generation is disabled in read-only mode. Use analysis tools to explore existing mediators."
        }
        "strada_create_system" => {
            "Code generation is disabled in read-only mode. Use analysis tools to explore existing systems."
        }
        _ => GENERIC_SUGGESTION,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReadOnlyCheckResult {
    pub allowed: bool,
    pub error: Option<String>,
    pub suggestion: Option<&'static str>,
}

impl ReadOnlyCheckResult {
    fn allow() -> Self {
        Self {
            allowed: true,
            ..Self::default()
        }
    }

    fn block(tool_name: &str, suggestion: &'static str) -> Self {
        Self {
            allowed: false,
            error: Some(format!("Tool '{tool_name}' is disabled in read-only mode.")),
            suggestion: Some(suggestion),
        }
    }
}

/// What the metadata-aware check needs to know about a tool.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReadOnlyToolTraits {
    pub read_only: Option<bool>,
    /// `read_only` was guessed from the tool's name or shape, not declared.
    pub read_only_inferred: Option<bool>,
}

/// The name list alone: the backstop for tools whose metadata claims too much.
pub fn check_read_only_block(tool_name: &str, read_only_mode: bool) -> ReadOnlyCheckResult {
    if !read_only_mode {
        return ReadOnlyCheckResult::allow();
    }
    let lower = to_lower_case(tool_name);
    // Namespaced tools (`tools:file_write`) are judged by their last part.
    let base = trim(&lower).rsplit(':').next().unwrap_or_default();
    if WRITE_TOOLS.contains(&base) {
        return ReadOnlyCheckResult::block(tool_name, suggestion(base));
    }
    ReadOnlyCheckResult::allow()
}

/// The gate for offering and dispatching a tool: in read-only mode only a tool that declares
/// itself read-only, and is not on the name list.
pub fn check_read_only_tool_access(
    tool_name: &str,
    read_only_mode: bool,
    traits: Option<ReadOnlyToolTraits>,
) -> ReadOnlyCheckResult {
    let by_name = check_read_only_block(tool_name, read_only_mode);
    if !read_only_mode || !by_name.allowed {
        return by_name;
    }
    let declared =
        traits.is_some_and(|t| t.read_only == Some(true) && t.read_only_inferred != Some(true));
    if declared {
        return ReadOnlyCheckResult::allow();
    }
    ReadOnlyCheckResult::block(tool_name, GENERIC_SUGGESTION)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadOnlyToolStub {
    pub tool_call_id: String,
    pub content: String,
    pub is_error: bool,
}

pub fn create_read_only_tool_stub(tool_name: &str, tool_call_id: &str) -> ReadOnlyToolStub {
    // A tool blocked by its metadata rather than its name gets the generic text.
    let check = check_read_only_block(tool_name, true);
    let error = check
        .error
        .unwrap_or_else(|| format!("Tool '{tool_name}' is disabled in read-only mode."));
    let suggestion = check.suggestion.unwrap_or(GENERIC_SUGGESTION);
    ReadOnlyToolStub {
        tool_call_id: tool_call_id.to_owned(),
        content: format!(
            "❌ {error}\n\n💡 {suggestion}\n\nTo enable write operations, set READ_ONLY_MODE=false in your environment."
        ),
        is_error: true,
    }
}

pub fn get_read_only_system_prompt() -> &'static str {
    "
## ⚠️ READ-ONLY MODE ACTIVE

You are currently operating in **read-only mode**. The following operations are **disabled**:

### Blocked Operations
- Creating, editing, or deleting files
- Executing shell commands
- Making git commits or pushing changes
- Generating new code (modules, components, systems)
- Running builds and tests (they write bin/ and obj/)

### Available Operations
- Reading files and searching code
- Analyzing project structure
- Searching memory and documentation

### How to Help in Read-Only Mode
1. **Analyze** the existing codebase thoroughly
2. **Search** for relevant code patterns and examples
3. **Explain** how the code works
4. **Suggest** improvements (but note they cannot be applied)
5. **Document** findings for later implementation

When the user asks for changes, explain what you would do if write mode were enabled, but clarify that you cannot make those changes in the current read-only configuration.
"
}
