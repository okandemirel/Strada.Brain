//! `src/security/read-only-guard.test.ts`.
//!
//! Where a case of the original goes through the `ReadOnlyGuard` class, the functions the class
//! hands on to are asked here.
#![cfg(unix)]

use sb_security::security::read_only_guard::{
    READ_TOOLS, ReadOnlyCheckResult, ReadOnlyToolTraits, WRITE_TOOLS, check_read_only_block,
    check_read_only_tool_access, create_read_only_tool_stub, get_read_only_system_prompt,
};

const DECLARED_READ_ONLY: Option<ReadOnlyToolTraits> = Some(ReadOnlyToolTraits {
    read_only: Some(true),
    read_only_inferred: None,
});

fn traits(read_only: Option<bool>, inferred: Option<bool>) -> Option<ReadOnlyToolTraits> {
    Some(ReadOnlyToolTraits {
        read_only,
        read_only_inferred: inferred,
    })
}

fn access(name: &str, mode: bool, traits: Option<ReadOnlyToolTraits>) -> ReadOnlyCheckResult {
    check_read_only_tool_access(name, mode, traits)
}

fn contains(text: Option<&str>, part: &str) -> bool {
    text.is_some_and(|t| t.contains(part))
}

#[test]
fn keeps_git_branch_list_while_git_branch_stays_blocked() {
    let list = check_read_only_block("git_branch_list", true);
    assert!(
        list.allowed,
        "branch listing survives a write-disabled phase"
    );
    let branch = check_read_only_block("git_branch", true);
    assert!(!branch.allowed);
}

#[test]
fn points_blocked_git_branch_at_the_listing_tool() {
    let branch = check_read_only_block("git_branch", true);
    assert!(contains(branch.suggestion, "git_branch_list"));
}

#[test]
fn classifies_git_branch_list_as_a_read_tool() {
    assert!(READ_TOOLS.contains(&"git_branch_list"));
    assert!(!WRITE_TOOLS.contains(&"git_branch_list"));
}

#[test]
fn block_allows_all_tools_when_disabled() {
    let result = check_read_only_block("file_write", false);
    assert!(result.allowed);
    assert_eq!(result.error, None);
}

#[test]
fn block_blocks_write_tools() {
    for tool in [
        "file_write",
        "file_edit",
        "file_delete",
        "git_commit",
        "shell_exec",
    ] {
        let result = check_read_only_block(tool, true);
        assert!(!result.allowed, "{tool}");
        assert!(contains(result.error.as_deref(), tool), "{tool}");
        assert!(result.suggestion.is_some(), "{tool}");
    }
}

#[test]
fn block_allows_read_tools() {
    for tool in [
        "file_read",
        "code_search",
        "git_status",
        "dotnet_list_packages",
    ] {
        assert!(check_read_only_block(tool, true).allowed, "{tool}");
    }
}

#[test]
fn block_provides_helpful_suggestions() {
    for (tool, hint) in [
        ("file_write", "file_read"),
        ("shell_exec", "built-in read tools"),
        ("git_commit", "git_status"),
    ] {
        let result = check_read_only_block(tool, true);
        assert!(contains(result.suggestion, hint), "{tool}");
    }
}

#[test]
fn block_handles_unknown_tools() {
    assert!(check_read_only_block("unknown_tool_xyz", true).allowed);
}

#[test]
fn block_normalizes_tool_names() {
    for name in ["FILE_WRITE", "File_Write", "  file_write  "] {
        assert!(!check_read_only_block(name, true).allowed, "{name:?}");
    }
}

#[test]
fn access_allows_everything_when_off() {
    assert!(access("vault_write_note", false, traits(Some(false), None)).allowed);
    assert!(access("anything", false, None).allowed);
}

#[test]
fn access_blocks_a_tool_whose_metadata_says_it_writes() {
    for name in [
        "vault_write_note",
        "obsidian_append",
        "unity_some_mcp_writer",
    ] {
        let result = access(name, true, traits(Some(false), None));
        assert!(!result.allowed, "{name}");
        assert!(contains(result.error.as_deref(), name), "{name}");
        assert!(result.suggestion.is_some(), "{name}");
    }
}

#[test]
fn access_treats_missing_or_guessed_metadata_as_a_write() {
    assert!(!access("mystery_tool", true, None).allowed);
    assert!(!access("mystery_tool", true, traits(None, None)).allowed);
    assert!(!access("plugin_reader", true, traits(Some(true), Some(true))).allowed);
}

#[test]
fn access_allows_a_declared_read_only_tool() {
    for name in ["file_read", "vault_search", "git_status", "plugin_reader"] {
        assert!(access(name, true, DECLARED_READ_ONLY).allowed, "{name}");
        assert!(access(name, true, traits(Some(true), Some(false))).allowed);
    }
}

#[test]
fn access_keeps_the_name_list_as_a_backstop() {
    let result = access("dotnet_build", true, DECLARED_READ_ONLY);
    assert!(!result.allowed);
    assert!(contains(result.suggestion, "bin/"));
}

#[test]
fn access_gives_a_metadata_blocked_tool_a_complete_stub() {
    let stub = create_read_only_tool_stub("vault_write_note", "call-1");
    assert!(
        stub.content
            .contains("Tool 'vault_write_note' is disabled in read-only mode.")
    );
    assert!(!stub.content.contains("undefined"));
}

#[test]
fn stub_is_an_error_result() {
    let result = create_read_only_tool_stub("file_write", "call-123");
    assert_eq!(result.tool_call_id, "call-123");
    assert!(result.is_error);
    assert!(result.content.contains("disabled in read-only mode"));
    assert!(result.content.contains("READ_ONLY_MODE"));
}

#[test]
fn stub_includes_the_suggestion() {
    let result = create_read_only_tool_stub("shell_exec", "call-456");
    assert!(result.content.contains("💡"));
    assert!(result.content.contains("Shell commands are disabled"));
}

#[test]
fn stub_names_the_tool() {
    let result = create_read_only_tool_stub("git_commit", "call-789");
    assert!(result.content.contains("git_commit"));
    assert!(result.content.contains("read-only mode"));
}

#[test]
fn prompt_is_not_empty() {
    let prompt = get_read_only_system_prompt();
    assert!(!prompt.is_empty());
    assert!(prompt.contains("READ-ONLY MODE"));
}

#[test]
fn prompt_lists_blocked_operations() {
    let prompt = get_read_only_system_prompt();
    assert!(prompt.contains("disabled"));
    assert!(prompt.contains("Blocked Operations"));
    assert!(prompt.contains("Available Operations"));
}

#[test]
fn prompt_guides_the_model() {
    let prompt = get_read_only_system_prompt();
    assert!(prompt.contains("How to Help"));
    assert!(prompt.contains("Analyze"));
    assert!(prompt.contains("Explain"));
}

// `canExecute` consults the name list; the traits here leave the decision to it.

#[test]
fn can_execute_allows_all_tools_when_disabled() {
    for name in ["file_write", "shell_exec", "file_read"] {
        assert!(access(name, false, None).allowed, "{name}");
    }
}

#[test]
fn can_execute_blocks_write_tools() {
    for name in ["file_write", "shell_exec", "git_commit"] {
        assert!(!access(name, true, DECLARED_READ_ONLY).allowed, "{name}");
    }
}

#[test]
fn can_execute_allows_read_tools() {
    for name in ["file_read", "code_search", "git_status"] {
        assert!(access(name, true, DECLARED_READ_ONLY).allowed, "{name}");
    }
}

#[test]
fn check_returns_detailed_results() {
    let result = check_read_only_block("file_write", true);
    assert!(!result.allowed);
    assert!(contains(result.error.as_deref(), "file_write"));
    assert!(result.suggestion.is_some());
}

#[test]
fn check_allows_when_disabled() {
    assert!(check_read_only_block("file_write", false).allowed);
}

#[test]
fn system_prompt_when_enabled() {
    let prompt = get_read_only_system_prompt();
    assert!(!prompt.is_empty());
    assert!(prompt.contains("READ-ONLY"));
}

#[test]
fn creates_a_stub_result() {
    let stub = create_read_only_tool_stub("file_write", "call-1");
    assert_eq!(stub.tool_call_id, "call-1");
    assert!(stub.is_error);
    assert!(stub.content.contains("disabled"));
}

#[test]
fn a_tool_on_no_list_and_without_metadata_is_blocked() {
    assert!(!access("custom_dangerous_tool", true, None).allowed);
    assert!(access("file_read", true, DECLARED_READ_ONLY).allowed);
}

#[test]
fn write_tools_contain_the_expected_tools() {
    for name in [
        "file_write",
        "file_edit",
        "file_delete",
        "file_rename",
        "file_delete_directory",
        "git_commit",
        "git_push",
        "shell_exec",
        "strada_create_module",
        "strada_create_component",
        "strada_create_mediator",
        "strada_create_system",
    ] {
        assert!(WRITE_TOOLS.contains(&name), "{name}");
    }
}

#[test]
fn write_tools_contain_no_read_tools() {
    for name in ["file_read", "code_search", "git_status"] {
        assert!(!WRITE_TOOLS.contains(&name), "{name}");
    }
}

#[test]
fn read_tools_contain_the_expected_tools() {
    for name in ["file_read", "code_search", "git_status", "git_log"] {
        assert!(READ_TOOLS.contains(&name), "{name}");
    }
    assert!(!READ_TOOLS.contains(&"dotnet_build"));
    assert!(!READ_TOOLS.contains(&"dotnet_test"));
    assert!(WRITE_TOOLS.contains(&"dotnet_build"));
    assert!(WRITE_TOOLS.contains(&"dotnet_test"));
}

#[test]
fn read_tools_contain_no_write_tools() {
    for name in ["file_write", "shell_exec", "git_commit"] {
        assert!(!READ_TOOLS.contains(&name), "{name}");
    }
}

#[test]
fn realistic_orchestrator_scenario() {
    let results: Vec<(bool, String)> = [
        ("call-1", "file_read"),
        ("call-2", "file_write"),
        ("call-3", "shell_exec"),
    ]
    .into_iter()
    .map(|(id, name)| {
        if access(name, true, DECLARED_READ_ONLY).allowed {
            return (false, "Success".to_owned());
        }
        let stub = create_read_only_tool_stub(name, id);
        (stub.is_error, stub.content)
    })
    .collect();
    assert!(!results[0].0);
    assert!(results[1].0);
    assert!(results[2].0);
    assert!(results[1].1.contains("disabled"));
    assert!(results[2].1.contains("disabled"));
}

#[test]
fn mixed_operations_in_disabled_mode() {
    for name in ["file_read", "file_write", "shell_exec"] {
        assert!(access(name, false, None).allowed, "{name}");
    }
}
