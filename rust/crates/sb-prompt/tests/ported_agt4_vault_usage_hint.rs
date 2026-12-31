//! `src/agents/context/vault-usage-hint.test.ts`: the cases about `buildToolUsageHints` alone.

use sb_prompt::agents::context::strada_knowledge::{VaultAvailability, build_tool_usage_hints};

fn hint(indexed_file_count: f64, framework_file_count: f64, indexing: bool) -> String {
    build_tool_usage_hints(Some(&VaultAvailability {
        indexed_file_count,
        framework_file_count,
        indexing,
    }))
}

#[test]
fn states_what_is_indexed_with_counts_the_agent_can_check() {
    let hint = hint(2907.0, 1214.0, false);
    assert!(hint.contains("2907"));
    assert!(hint.contains("1214"));
    assert!(hint.contains("vault_search"));
    assert!(hint.contains("Strada.Core"));
}

#[test]
fn does_not_send_the_agent_to_a_vault_with_nothing_of_this_project_in_it() {
    let hint = hint(0.0, 0.0, false);
    assert!(hint.to_ascii_lowercase().contains("not indexed"));
    assert!(
        hint.contains("glob_search") || hint.contains("grep_search") || hint.contains("file_read")
    );
    assert!(!hint.contains("Start code and symbol lookup with `vault_search`"));
}

#[test]
fn omits_the_framework_clause_when_no_framework_sources_are_indexed() {
    let hint = hint(40.0, 0.0, false);
    assert!(hint.contains("40"));
    assert!(!hint.contains("Strada.Core"));
    assert!(hint.contains("vault_search"));
}

#[test]
fn says_nothing_when_there_is_no_vault_at_all() {
    assert_eq!(build_tool_usage_hints(None), "");
}

#[test]
fn warns_that_the_agents_own_in_task_writes_may_be_missing() {
    let hint = hint(100.0, 0.0, false);
    assert!(
        hint.to_ascii_lowercase()
            .contains("files you write during this task may not")
    );
    assert!(hint.contains("file_read"));
}

#[test]
fn says_the_vault_is_still_indexing_not_that_the_project_is_unindexed() {
    let hint = hint(12.0, 0.0, true).to_ascii_lowercase();
    assert!(hint.contains("still being indexed"));
    assert!(hint.contains("partial"));
    assert!(!hint.contains("not indexed"));
    assert!(!hint.contains("12"));
}
