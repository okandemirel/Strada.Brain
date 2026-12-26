//! F3-DIFF 1: the consensus review shows a tool call's arguments as the original does, whatever
//! they are.

#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
mod w5_krn2_core_common;

use std::rc::Rc;

use sb_config::config::config_types::ConsensusMode;
use sb_contracts::agent_core::routing::routing_types::*;
use sb_js::json::{self, Value};
use sb_kernel::agent_core::routing::consensus_manager::*;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use w5_krn2_core_common::{response, reviewer};

fn text(value: &Value, key: &str) -> String {
    value.get(key).unwrap().as_str().unwrap().to_string_lossy()
}

#[test]
fn a_call_reaches_the_reviewer_with_its_arguments_as_they_are() {
    let file = std::env::temp_dir().join(format!("sb-f3-consensus-{}.log", std::process::id()));
    sb_log::create_logger("error", file.to_str().unwrap()).unwrap();
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-kernel/F3-DIFF/cases.json"
    );
    let fixture = json::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
    for case in fixture.get("cases").unwrap().as_array().unwrap() {
        let name = text(case, "name");
        let input = case.get("in").unwrap().get("input").cloned();
        let expected = case.get("ok").unwrap();
        let mock = reviewer(vec![Ok(response("APPROVE"))]);
        let health =
            ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
        let config = ConsensusConfig {
            mode: ConsensusMode::Always,
            threshold: 1.0,
            ..ConsensusConfig::default()
        };
        let manager = Rc::new(ConsensusManager::new(config, health).unwrap());
        let params = VerifyParams {
            original_output: OriginalOutput {
                text: None,
                tool_calls: Some(vec![OriginalToolCall {
                    name: "file_write".to_owned(),
                    input: input.unwrap_or(Value::Undefined),
                }]),
            },
            original_provider: "claude".to_owned(),
            task: TaskClassification {
                r#type: TaskType::CodeGeneration,
                complexity: TaskComplexity::parse("moderate").unwrap(),
                criticality: TaskCriticality::parse("high").unwrap(),
            },
            confidence: 0.1,
            review_provider: mock.clone(),
            prompt: "Do it".into(),
        };
        let result = sb_rt::run(async move { manager.verify(params).await }).unwrap();
        let asked = mock
            .calls
            .borrow()
            .first()
            .map(|c| c.content.clone())
            .unwrap_or_default();
        assert_eq!(asked, text(expected, "asked"), "{name}");
        assert_eq!(
            result.agreed,
            expected.get("agreed") == Some(&Value::Bool(true)),
            "{name}"
        );
        assert_eq!(
            result.reasoning.unwrap().to_string_lossy(),
            text(expected, "reasoning"),
            "{name}"
        );
    }
}
