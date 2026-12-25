//! `learning/chains/chain-types.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_contracts::config::subsystem_config_types::{ChainResilienceConfig, ToolChainConfig};
use sb_contracts::core::event_bus::*;
use sb_contracts::core::tool_registry_types::{ToolCategories, ToolCategory};
use sb_contracts::learning::chains::chain_types::*;
use sb_contracts::learning::types::InstinctType;
use sb_js::JsString;
use sb_js::json::{Value, parse};
use sb_js::zod::Schema;

fn json(text: &str) -> Value {
    parse(text).unwrap()
}

fn accepts(schema: Schema, text: &str) -> bool {
    schema.safe_parse(json(text)).is_ok()
}

fn names(list: &[&str]) -> Vec<JsString> {
    list.iter().map(|n| JsString::from(*n)).collect()
}

#[test]
fn should_validate_a_valid_step_mapping() {
    assert!(accepts(
        chain_step_mapping_schema(),
        r#"{"stepIndex":0,"parameterName":"filePath","source":"userInput"}"#
    ));
}

#[test]
fn should_accept_optional_source_key_and_default_value() {
    assert!(accepts(
        chain_step_mapping_schema(),
        r#"{"stepIndex":1,"parameterName":"content","source":"previousOutput","sourceKey":"outputPath","defaultValue":"fallback"}"#
    ));
}

#[test]
fn should_reject_negative_step_index() {
    assert!(!accepts(
        chain_step_mapping_schema(),
        r#"{"stepIndex":-1,"parameterName":"filePath","source":"userInput"}"#
    ));
}

#[test]
fn should_reject_non_integer_step_index() {
    assert!(!accepts(
        chain_step_mapping_schema(),
        r#"{"stepIndex":1.5,"parameterName":"filePath","source":"userInput"}"#
    ));
}

#[test]
fn should_reject_invalid_source_enum_value() {
    assert!(!accepts(
        chain_step_mapping_schema(),
        r#"{"stepIndex":0,"parameterName":"filePath","source":"unknown"}"#
    ));
}

fn metadata(sequence: &str, rate: &str, occurrences: &str, more: &str) -> String {
    format!(
        r#"{{"toolSequence":{sequence},"parameterMappings":[],"successRate":{rate},"occurrences":{occurrences}{more}}}"#
    )
}

const PAIR: &str = r#"["file_read","file_write"]"#;

#[test]
fn should_validate_a_valid_chain_metadata() {
    assert!(accepts(
        chain_metadata_schema(),
        &metadata(PAIR, "0.85", "5", "")
    ));
}

#[test]
fn should_accept_optional_source_trajectory_ids() {
    let text = metadata(
        PAIR,
        "0.85",
        "5",
        r#","sourceTrajectoryIds":["traj_1","traj_2"]"#,
    );
    assert!(accepts(chain_metadata_schema(), &text));
}

#[test]
fn should_reject_tool_sequence_with_fewer_than_2_tools() {
    assert!(!accepts(
        chain_metadata_schema(),
        &metadata(r#"["file_read"]"#, "0.85", "5", "")
    ));
}

fn eleven(each: impl Fn(usize) -> String) -> String {
    format!("[{}]", (0..11).map(each).collect::<Vec<_>>().join(","))
}

#[test]
fn should_reject_tool_sequence_with_more_than_10_tools() {
    let tools = eleven(|i| format!(r#""tool_{i}""#));
    assert!(!accepts(
        chain_metadata_schema(),
        &metadata(&tools, "0.85", "5", "")
    ));
}

#[test]
fn should_reject_success_rate_outside_0_1_range() {
    assert!(!accepts(
        chain_metadata_schema(),
        &metadata(PAIR, "1.5", "5", "")
    ));
}

#[test]
fn should_reject_occurrences_less_than_1() {
    assert!(!accepts(
        chain_metadata_schema(),
        &metadata(PAIR, "0.85", "0", "")
    ));
}

fn output(name: &str, description: &str, more: &str) -> String {
    format!(r#"{{"name":"{name}","description":"{description}","parameterMappings":[]{more}}}"#)
}

const DESCRIPTION: &str = "Reads a file then writes the content to another location";

#[test]
fn should_validate_a_valid_llm_output() {
    assert!(accepts(
        llm_chain_output_schema(),
        &output("read_and_write", DESCRIPTION, "")
    ));
}

#[test]
fn should_accept_optional_input_schema() {
    let more = r#","inputSchema":{"type":"object","properties":{}}"#;
    assert!(accepts(
        llm_chain_output_schema(),
        &output("read_and_write", DESCRIPTION, more)
    ));
}

#[test]
fn should_reject_name_shorter_than_3_chars() {
    assert!(!accepts(
        llm_chain_output_schema(),
        &output("ab", DESCRIPTION, "")
    ));
}

#[test]
fn should_reject_name_longer_than_50_chars() {
    assert!(!accepts(
        llm_chain_output_schema(),
        &output(&"a".repeat(51), DESCRIPTION, "")
    ));
}

#[test]
fn should_reject_name_not_matching_snake_case_pattern() {
    assert!(!accepts(
        llm_chain_output_schema(),
        &output("ReadAndWrite", DESCRIPTION, "")
    ));
}

#[test]
fn should_reject_description_shorter_than_10_chars() {
    assert!(!accepts(
        llm_chain_output_schema(),
        &output("read_and_write", "short", "")
    ));
}

#[test]
fn should_reject_description_longer_than_300_chars() {
    assert!(!accepts(
        llm_chain_output_schema(),
        &output("read_and_write", &"x".repeat(301), "")
    ));
}

#[test]
fn candidate_chain_should_have_the_correct_shape() {
    let candidate = CandidateChain {
        tool_names: vec!["file_read".to_owned(), "file_write".to_owned()],
        occurrences: 3.0,
        success_count: 2.0,
        sample_steps: Vec::new(),
        key: "file_read->file_write".to_owned(),
    };
    assert_eq!(candidate.tool_names.len(), 2);
    assert_eq!(candidate.occurrences, 3.0);
    assert_eq!(candidate.success_count, 2.0);
    assert_eq!(candidate.key, "file_read->file_write");
}

fn resilience() -> ChainResilienceConfig {
    ChainResilienceConfig {
        rollback_enabled: true,
        parallel_enabled: true,
        max_parallel_branches: 4.0,
        compensation_timeout_ms: 30000.0,
    }
}

fn tool_chain_config() -> ToolChainConfig {
    ToolChainConfig {
        enabled: true,
        min_occurrences: 3.0,
        success_rate_threshold: 0.8,
        max_active: 10.0,
        max_age_days: 30.0,
        llm_budget_per_cycle: 3.0,
        min_chain_length: 2.0,
        max_chain_length: 5.0,
        detection_interval_ms: 300_000.0,
        resilience: resilience(),
    }
}

#[test]
fn should_have_all_10_fields() {
    // The pattern names every field, so it stops compiling when one is added or removed.
    let ToolChainConfig {
        enabled: _,
        min_occurrences: _,
        success_rate_threshold: _,
        max_active: _,
        max_age_days: _,
        llm_budget_per_cycle: _,
        min_chain_length: _,
        max_chain_length: _,
        detection_interval_ms: _,
        resilience: _,
    } = tool_chain_config();
}

#[test]
fn should_accept_tool_chain_as_a_valid_instinct_type() {
    assert_eq!(InstinctType::from("tool_chain"), InstinctType::ToolChain);
    assert_eq!(InstinctType::ToolChain.as_str(), "tool_chain");
}

#[test]
fn should_include_chain_detected_event_type() {
    let event = LearningEvent::ChainDetected(ChainDetectedEvent {
        chain_name: "test".to_owned(),
        tool_sequence: vec!["a".to_owned(), "b".to_owned()],
        occurrences: 1.0,
        success_rate: 0.9,
        instinct_id: "instinct_1".to_owned(),
        timestamp: 1.0,
    });
    assert!(matches!(event, LearningEvent::ChainDetected(e) if e.chain_name == "test"));
}

fn executed(success: bool) -> ChainExecutionEvent {
    ChainExecutionEvent {
        chain_name: "test".to_owned(),
        success,
        step_results: vec![ChainStepOutcome {
            step_id: "step_0".into(),
            tool: "a".to_owned(),
            success,
            duration_ms: 100.0,
        }],
        total_duration_ms: 100.0,
        timestamp: 1.0,
        parallel_branches: None,
        cancelled_steps: None,
        rollback_report: None,
        forward_recovery: None,
    }
}

#[test]
fn should_include_chain_executed_event_type() {
    let event = LearningEvent::ChainExecuted(executed(true));
    assert!(matches!(event, LearningEvent::ChainExecuted(e) if e.success));
}

#[test]
fn should_include_chain_invalidated_event_type() {
    let event = LearningEvent::ChainInvalidated(ChainInvalidatedEvent {
        chain_name: "test".to_owned(),
        reason: JsString::from("success rate dropped"),
        timestamp: 1.0,
    });
    assert!(
        matches!(event, LearningEvent::ChainInvalidated(e) if e.reason.to_string_lossy() == "success rate dropped")
    );
}

#[test]
fn should_have_composite_category() {
    assert_eq!(ToolCategories::COMPOSITE.as_str(), "composite");
}

#[test]
fn should_accept_composite_as_tool_category() {
    let category = ToolCategory::Composite;
    assert_eq!(category.as_str(), "composite");
}

#[test]
fn should_validate_a_valid_compensating_action() {
    assert!(accepts(
        compensating_action_schema(),
        r#"{"toolName":"file_delete","inputMappings":{"filePath":"outputPath"}}"#
    ));
}

#[test]
fn should_accept_empty_input_mappings() {
    assert!(accepts(
        compensating_action_schema(),
        r#"{"toolName":"undo_create","inputMappings":{}}"#
    ));
}

#[test]
fn compensating_action_should_reject_missing_tool_name() {
    assert!(!accepts(
        compensating_action_schema(),
        r#"{"inputMappings":{}}"#
    ));
}

fn parsed_step(text: &str) -> ChainStepNode {
    let data = chain_step_node_schema().safe_parse(json(text)).unwrap();
    ChainStepNode::from_parsed(&data).unwrap()
}

#[test]
fn should_validate_a_minimal_step_node_with_defaults() {
    let step = parsed_step(r#"{"stepId":"step_1","toolName":"file_read"}"#);
    assert!(step.depends_on.is_empty());
    assert!(!step.reversible);
    assert_eq!(step.compensating_action, None);
}

#[test]
fn should_validate_a_fully_specified_step_node() {
    let step = parsed_step(
        r#"{"stepId":"step_2","toolName":"file_write","dependsOn":["step_1"],"reversible":true,"compensatingAction":{"toolName":"file_delete","inputMappings":{"path":"outputPath"}}}"#,
    );
    assert!(step.reversible);
    assert_eq!(
        step.compensating_action.map(|c| c.tool_name),
        Some(JsString::from("file_delete"))
    );
}

#[test]
fn should_reject_missing_step_id() {
    assert!(!accepts(
        chain_step_node_schema(),
        r#"{"toolName":"file_read"}"#
    ));
}

#[test]
fn step_node_should_reject_missing_tool_name() {
    assert!(!accepts(chain_step_node_schema(), r#"{"stepId":"step_1"}"#));
}

const STEPS: &str = r#"[{"stepId":"step_0","toolName":"file_read"},{"stepId":"step_1","toolName":"file_write","dependsOn":["step_0"]}]"#;

fn v2(version: &str, steps: &str, more: &str) -> String {
    format!(
        r#"{{{version}"toolSequence":{PAIR},"steps":{steps},"parameterMappings":[],"isFullyReversible":false,"successRate":0.85,"occurrences":5{more}}}"#
    )
}

const V2: &str = r#""version":2,"#;

#[test]
fn should_validate_valid_v2_metadata() {
    assert!(accepts(chain_metadata_v2_schema(), &v2(V2, STEPS, "")));
}

#[test]
fn should_reject_v1_metadata_missing_version_2() {
    assert!(!accepts(
        chain_metadata_v2_schema(),
        &metadata(PAIR, "0.85", "5", "")
    ));
}

#[test]
fn should_reject_version_1() {
    assert!(!accepts(
        chain_metadata_v2_schema(),
        &v2(r#""version":1,"#, STEPS, "")
    ));
}

#[test]
fn should_reject_fewer_than_2_steps() {
    let one = r#"[{"stepId":"step_0","toolName":"file_read"}]"#;
    assert!(!accepts(chain_metadata_v2_schema(), &v2(V2, one, "")));
}

#[test]
fn should_reject_more_than_10_steps() {
    let steps = eleven(|i| format!(r#"{{"stepId":"step_{i}","toolName":"tool_{i}"}}"#));
    assert!(!accepts(chain_metadata_v2_schema(), &v2(V2, &steps, "")));
}

#[test]
fn v2_should_accept_optional_source_trajectory_ids() {
    let more = r#","sourceTrajectoryIds":["traj_1"]"#;
    assert!(accepts(chain_metadata_v2_schema(), &v2(V2, STEPS, more)));
}

fn llm_v2(steps: &str, reversible: &str) -> String {
    output(
        "read_and_write",
        DESCRIPTION,
        &format!("{steps}{reversible}"),
    )
}

#[test]
fn should_validate_a_valid_v2_llm_output() {
    let text = llm_v2(
        &format!(r#","steps":{STEPS}"#),
        r#","isFullyReversible":false"#,
    );
    assert!(accepts(llm_chain_output_v2_schema(), &text));
}

#[test]
fn should_reject_missing_steps_array() {
    let text = llm_v2("", r#","isFullyReversible":false"#);
    assert!(!accepts(llm_chain_output_v2_schema(), &text));
}

#[test]
fn should_reject_missing_is_fully_reversible() {
    let text = llm_v2(&format!(r#","steps":{STEPS}"#), "");
    assert!(!accepts(llm_chain_output_v2_schema(), &text));
}

fn v1(sequence: &[&str], ids: Option<&[&str]>) -> ChainMetadata {
    ChainMetadata {
        tool_sequence: names(sequence),
        parameter_mappings: Vec::new(),
        success_rate: 0.85,
        occurrences: 5.0,
        source_trajectory_ids: ids.map(names),
        description: None,
    }
}

#[test]
fn should_convert_v1_metadata_to_valid_v2_with_sequential_steps() {
    let tools = ["file_read", "file_write", "git_commit"];
    let v2 = migrate_v1_to_v2(&v1(&tools, None));
    assert_eq!(v2.steps.len(), 3);
    assert!(!v2.is_fully_reversible);
    for (i, step) in v2.steps.iter().enumerate() {
        assert_eq!(step.step_id, JsString::from(format!("step_{i}")));
        assert_eq!(step.tool_name, JsString::from(tools[i]));
        let before: Vec<JsString> = (i.checked_sub(1))
            .map(|p| JsString::from(format!("step_{p}")))
            .into_iter()
            .collect();
        assert_eq!(step.depends_on, before);
        assert!(!step.reversible);
    }
}

#[test]
fn should_produce_v2_that_passes_the_v2_schema() {
    // Every member but the empty mappings is what the migration gave.
    let ChainMetadataV2 {
        tool_sequence,
        steps,
        parameter_mappings,
        is_fully_reversible,
        success_rate,
        occurrences,
        source_trajectory_ids,
        description,
    } = migrate_v1_to_v2(&v1(&["a", "b"], Some(&["traj_1"])));
    assert!(parameter_mappings.is_empty());
    assert_eq!(description, None);
    let list = |items: &[JsString]| {
        let quoted: Vec<String> = items
            .iter()
            .map(|s| format!(r#""{}""#, s.to_string_lossy()))
            .collect();
        format!("[{}]", quoted.join(","))
    };
    let steps: Vec<String> = steps
        .iter()
        .map(|s| {
            format!(
                r#"{{"stepId":"{}","toolName":"{}","dependsOn":{},"reversible":{}}}"#,
                s.step_id.to_string_lossy(),
                s.tool_name.to_string_lossy(),
                list(&s.depends_on),
                s.reversible
            )
        })
        .collect();
    let text = format!(
        r#"{{"version":2,"toolSequence":{},"steps":[{}],"parameterMappings":[],"isFullyReversible":{is_fully_reversible},"successRate":{success_rate},"occurrences":{occurrences},"sourceTrajectoryIds":{}}}"#,
        list(&tool_sequence),
        steps.join(","),
        list(&source_trajectory_ids.unwrap()),
    );
    assert!(accepts(chain_metadata_v2_schema(), &text));
}

#[test]
fn should_preserve_source_trajectory_ids_from_v1() {
    let v2 = migrate_v1_to_v2(&v1(&["a", "b"], Some(&["t1", "t2"])));
    assert_eq!(v2.source_trajectory_ids, Some(names(&["t1", "t2"])));
}

fn report(
    success: bool,
    state: RollbackStepState,
    final_state: RollbackFinalState,
) -> RollbackReport {
    RollbackReport {
        steps_completed: names(&["step_0"]),
        steps_rolled_back: vec![RollbackStepResult {
            step_id: JsString::from("step_0"),
            tool: JsString::from("undo_write"),
            success,
            duration_ms: 100.0,
            state,
        }],
        rollback_failures: if success {
            Vec::new()
        } else {
            names(&["step_0"])
        },
        final_state,
    }
}

#[test]
fn rollback_report_should_have_the_correct_shape() {
    let report = report(
        true,
        RollbackStepState::RolledBack,
        RollbackFinalState::FullyRolledBack,
    );
    assert_eq!(report.final_state.as_str(), "fully_rolled_back");
    assert_eq!(report.steps_rolled_back[0].state.as_str(), "rolledBack");
}

#[test]
fn should_support_rollback_failed_state() {
    let report = report(
        false,
        RollbackStepState::RollbackFailed,
        RollbackFinalState::RollbackFailed,
    );
    assert_eq!(report.final_state.as_str(), "rollback_failed");
    assert!(report.rollback_failures.contains(&JsString::from("step_0")));
}

#[test]
fn should_have_all_4_fields() {
    let ChainResilienceConfig {
        rollback_enabled: _,
        parallel_enabled: _,
        max_parallel_branches: _,
        compensation_timeout_ms: _,
    } = resilience();
}

#[test]
fn should_have_resilience_sub_object() {
    let config = tool_chain_config();
    assert!(config.resilience.rollback_enabled);
    assert_eq!(config.resilience.max_parallel_branches, 4.0);
}

#[test]
fn should_include_chain_rollback_event_type() {
    let event = ChainRollbackEvent {
        chain_name: "test_chain".to_owned(),
        failed_step: JsString::from("step_2"),
        compensation_results: vec![ChainCompensationResult {
            step_id: JsString::from("step_1"),
            tool: JsString::from("undo_write"),
            success: true,
            duration_ms: 100.0,
            state: RollbackStepState::RolledBack,
        }],
        total_duration_ms: 200.0,
        timestamp: 1.0,
    };
    assert_eq!(event.chain_name, "test_chain");
    assert_eq!(event.compensation_results[0].state.as_str(), "rolledBack");
}

#[test]
fn should_accept_optional_parallel_branches_and_rollback_report() {
    let event = ChainExecutionEvent {
        parallel_branches: Some(3.0),
        cancelled_steps: Some(names(&["step_3"])),
        forward_recovery: Some(false),
        ..executed(false)
    };
    assert_eq!(event.parallel_branches, Some(3.0));
    assert_eq!(event.cancelled_steps, Some(names(&["step_3"])));
}
