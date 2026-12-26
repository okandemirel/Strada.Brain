//! `src/agents/tool-failure-log.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_turn::agents::orchestrator_tool_execution::{failure_target, first_meaningful_line};

fn first(content: &str) -> String {
    first_meaningful_line(&JsString::from(content))
        .unwrap()
        .to_string_lossy()
}

/// UTF-16 units, as `.length` counts.
fn first_len(content: &str) -> usize {
    first_meaningful_line(&JsString::from(content))
        .unwrap()
        .len()
}

fn input(fields: &[(&str, &str)]) -> Object {
    fields.iter().map(|(k, v)| (*k, Value::from(*v))).collect()
}

fn target(fields: &[(&str, &str)]) -> Option<String> {
    failure_target(&input(fields)).map(|t| t.to_string_lossy())
}

fn target_len(key: &str, value: &str) -> usize {
    failure_target(&input(&[(key, value)])).unwrap().len()
}

mod what_gets_kept_from_a_failure {
    use super::*;

    #[test]
    fn keeps_the_cause_not_just_the_generic_headline() {
        let content = "Scene NOT assembled.\nCreated 3 artifact(s), assigned 0 field(s).\nProblems:\n  boot.GameBootstrapper._gameConfig: unresolved reference 'cfg'";
        assert_eq!(
            first(content),
            "Scene NOT assembled. boot.GameBootstrapper._gameConfig: unresolved reference 'cfg'"
        );
    }

    #[test]
    fn keeps_just_the_headline_when_there_is_no_detail_section() {
        let text = "Error: no Unity editor found for this project.";
        assert_eq!(first(text), text);
    }

    #[test]
    fn skips_leading_blank_lines_rather_than_reporting_nothing() {
        assert_eq!(
            first("\n\n   \nError: no Unity editor found"),
            "Error: no Unity editor found"
        );
    }

    #[test]
    fn truncates_a_wall_of_compiler_output() {
        let long = format!("error CS0103: {}", "x".repeat(2000));
        assert_eq!(first_len(&long), 300);
    }

    #[test]
    fn is_empty_for_an_empty_result_rather_than_throwing() {
        assert_eq!(first(""), "");
        assert_eq!(first("\n \n"), "");
    }
}

mod a_result_that_is_a_document_not_a_sentence {
    use super::*;

    #[test]
    fn reads_the_reason_out_of_json_instead_of_logging_a_brace() {
        let content = r#"{"ok":false,"results":[{"tool":"shell_exec","error":"shell command looks destructive"}]}"#;
        assert_eq!(first(content), "error: shell command looks destructive");
    }

    #[test]
    fn prefers_the_most_direct_field_when_several_could_serve() {
        let content = r#"{"summary":"batch finished","error":"write refused"}"#;
        assert_eq!(first(content), "error: write refused");
    }

    #[test]
    fn falls_back_to_the_text_reading_when_the_json_says_nothing_useful() {
        assert_eq!(first(r#"{"count": 3}"#), r#"{"count": 3}"#);
    }

    #[test]
    fn is_not_confused_by_text_that_merely_starts_with_a_brace() {
        assert_eq!(first("{not json at all\nsecond line"), "{not json at all");
    }
}

mod a_verdict_buried_under_its_own_evidence {
    use super::*;

    const VERIFY_RESULT: &str = r#"{"status":"failed","summary":{"compileIssues":4,"testFailures":0,"buildSuccess":null},"evidence":{"console":{"entries":[{"message":"Mono: successfully reloaded assembly","type":"Log"},{"message":"Assets/Scripts/Library/ShelfIndex.cs(14,9): error CS0246","type":"Error"}]}}}"#;

    #[test]
    fn reports_the_verdict_not_the_first_line_of_the_log_it_attached() {
        assert_eq!(first(VERIFY_RESULT), "status: failed (compileIssues=4)");
    }

    #[test]
    fn keeps_a_stated_reason_ahead_of_the_verdict_when_the_tool_gives_one() {
        let content = r#"{"status":"failed","error":"no Unity editor found for this project","summary":{"compileIssues":3}}"#;
        assert_eq!(
            first(content),
            "error: no Unity editor found for this project"
        );
    }

    #[test]
    fn names_the_status_alone_when_nothing_was_counted() {
        assert_eq!(
            first(r#"{"status":"timeout","summary":{}}"#),
            "status: timeout"
        );
    }

    #[test]
    fn prefers_a_shallow_reason_over_one_nested_in_attached_evidence() {
        let content = r#"{"evidence":{"console":{"entries":[{"message":"reloaded assembly"}]}},"failure":{"reason":"compile never finished"}}"#;
        assert_eq!(first(content), "reason: compile never finished");
    }
}

mod what_the_call_was_aimed_at {
    use super::*;

    #[test]
    fn names_the_path_a_read_missed() {
        let path = "Assets/Scripts/Library/LoanDesk.cs";
        assert_eq!(target(&[("path", path)]).as_deref(), Some(path));
    }

    #[test]
    fn finds_the_target_under_whichever_key_the_tool_uses() {
        for (key, value) in [("directory", "Assets/Nowhere"), ("pattern", "**/*.prefab")] {
            assert_eq!(target(&[(key, value)]).as_deref(), Some(value));
        }
        let query = "which service writes the save file";
        assert_eq!(
            target(&[("query", query), ("vaultId", "self")]).as_deref(),
            Some(query)
        );
    }

    #[test]
    fn keeps_free_form_content_out_of_the_log_a_search_query_is_the_searchs_target_not_content() {
        assert_eq!(target(&[("content", "a whole file body")]), None);
        let prose = [
            ("content", "a whole file body"),
            ("text", "prose"),
            ("message", "prose"),
        ];
        assert_eq!(target(&prose), None);
    }

    #[test]
    fn truncates_a_path_long_enough_to_bury_the_line() {
        let long = format!("Assets/{}Thing.cs", "deep/".repeat(80));
        assert_eq!(target_len("path", &long), 160);
    }

    #[test]
    fn says_nothing_when_the_call_had_no_target() {
        let mut recompile = Object::new();
        recompile.insert("recompile", Value::Bool(true));
        assert_eq!(failure_target(&recompile), None);
        // A call with no input has an empty one here.
        assert_eq!(failure_target(&Object::new()), None);
    }
}

mod a_shell_failure_names_the_command {
    use super::*;

    #[test]
    fn treats_the_command_as_the_target() {
        let command = "unity -batchmode -quit";
        assert_eq!(target(&[("command", command)]).as_deref(), Some(command));
    }

    #[test]
    fn keeps_a_path_ahead_of_the_command_when_a_tool_carries_both() {
        let found = target(&[("command", "cat x"), ("path", "Assets/Thing.cs")]);
        assert_eq!(found.as_deref(), Some("Assets/Thing.cs"));
    }

    #[test]
    fn truncates_a_command_long_enough_to_bury_the_line() {
        let long = format!("echo {}", "x".repeat(400));
        assert_eq!(target_len("command", &long), 160);
    }
}

mod a_result_too_long_to_arrive_whole {
    use super::*;

    #[test]
    fn reads_the_reason_out_of_the_fragment() {
        let truncated = "{\n  \"status\": \"failed\",\n  \"reason\": \"Headless compile failed with 3 error(s).\",\n  \"compile\": {\n    \"sou";
        assert_eq!(
            first(truncated),
            "reason: Headless compile failed with 3 error(s)."
        );
    }

    #[test]
    fn falls_back_to_the_status_when_no_reason_survived_the_cut() {
        assert_eq!(
            first("{\n  \"status\": \"timeout\",\n  \"compile\": {\n    \"iss"),
            "status: timeout (result truncated)"
        );
    }

    #[test]
    fn says_the_result_was_unreadable_rather_than_logging_a_brace() {
        assert_eq!(
            first("{\n  \"compile\": {\n    \"isCompiling\": tr"),
            "unreadable result"
        );
    }

    #[test]
    fn still_prefers_a_parsed_reason_when_the_document_is_whole() {
        assert_eq!(
            first(r#"{"status":"failed","reason":"whole document"}"#),
            "reason: whole document"
        );
    }
}

mod a_truncated_batch_result {
    use super::*;

    #[test]
    fn counts_the_failures_it_can_see_instead_of_admitting_defeat() {
        let truncated = [
            "{",
            "  \"results\": [",
            "    { \"tool\": \"file_read\", \"success\": true, \"content\": \"namespace Game {\" },",
            "    { \"tool\": \"file_read\", \"success\": false, \"error\": \"file not found: Assets/Library/ShelfIndex.cs\" },",
            "    { \"tool\": \"file_read\", \"success\": false, \"error\": \"file not found: Assets/Library/LoanRecord.cs\" },",
            "    { \"tool\": \"file_read\", \"success\": true, \"content\": \"public class Catal",
        ]
        .join("\n");
        let summary = first(&truncated);
        assert!(summary.contains("2 of 4"), "{summary}");
        assert!(summary.contains("ShelfIndex.cs"), "{summary}");
        assert!(!summary.contains("unreadable"), "{summary}");
    }

    #[test]
    fn does_not_describe_a_batch_where_every_operation_succeeded() {
        let all_fine =
            "{ \"results\": [ { \"tool\": \"file_read\", \"success\": true, \"content\": \"abc";
        let summary = first(all_fine);
        assert!(!summary.contains("operation(s) failed"), "{summary}");
    }
}

mod failure_target_names_the_scope_of_a_play_mode_run {
    use super::*;

    #[test]
    fn keeps_the_test_filter_an_empty_run_without_it_cannot_be_diagnosed() {
        let mut call = input(&[("testFilter", "Library.Loans.Tests")]);
        call.insert("capture", Value::Bool(true));
        assert_eq!(
            failure_target(&call),
            Some(JsString::from("Library.Loans.Tests"))
        );
    }
}

mod failure_target_names_the_product_of_an_asset_store_call {
    use super::*;

    #[test]
    fn keeps_the_product_id() {
        let found = target(&[("action", "download-info"), ("productId", "40513")]);
        assert_eq!(found.as_deref(), Some("40513"));
    }
}
