//! W12-NULL1, checker: missing arguments handed to the tools that answer for themselves,
//! replayed against the original's own (`fixtures/sb-agent/W12-NULL1/checker/no-input.ts`).

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::rc::Rc;

use sb_browser::agents::tools::browser_automation::BrowserAutomationTool;
use sb_contracts::agents::multi::delegation::delegation_types::{
    DelegationRequest, DelegationResult, DelegationTypeConfig, ModelTier,
};
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::{Object, Value};
use sb_orchestrate::agents::multi::delegation::delegation_tool::{
    DelegationParent, DelegationTool, Delegator,
};
use sb_orchestrate::agents::multi::delegation::swarm_tool::SwarmTool;
use sb_records::dashboard::metrics::{DashboardSnapshot, MemoryStats};
use sb_replay::{Outcome, TempDir, first_difference};
use sb_tools::agents::tools::agent_status::{AgentStatusTool, SnapshotSource};
use sb_tools::agents::tools::learning_stats::LearningStatsTool;

/// Nothing is asked where the read fails first.
struct Nothing;

impl SnapshotSource for Nothing {
    fn get_snapshot(&self, _: Option<MemoryStats>) -> Result<DashboardSnapshot, AppError> {
        panic!("no metrics are read")
    }
}

impl Delegator for Nothing {
    fn delegate(
        self: Rc<Self>,
        _: DelegationRequest,
    ) -> LocalFuture<'static, Result<DelegationResult, AppError>> {
        panic!("nobody is delegated to")
    }
}

#[test]
fn a_tool_that_answers_for_itself_throws_on_missing_arguments_as_the_original_does() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-agent/W12-NULL1/checker/no-input.json");
    let cases = sb_replay::load_here(&fixture).unwrap();
    let logs = TempDir::new().unwrap();
    sb_log::create_logger("error", &format!("{}/app.log", logs.path())).unwrap();
    sb_rt::run(async move {
        let kind = DelegationTypeConfig {
            name: "research".to_owned(),
            tier: ModelTier::Cheap,
            timeout_ms: 1000.0,
            max_iterations: 1.0,
            system_prompt: None,
        };
        let parent = || DelegationParent::Id("p".to_owned());
        let tools: [Rc<dyn ITool>; 5] = [
            Rc::new(DelegationTool::new(
                kind.clone(),
                Rc::new(Nothing),
                parent(),
                1.0,
            )),
            Rc::new(SwarmTool::new(
                vec![kind],
                Rc::new(Nothing),
                parent(),
                1.0,
                3.0,
            )),
            Rc::new(AgentStatusTool::new(
                Rc::new(Nothing),
                Box::new(|| Ok(0.0)),
                Box::new(|| Ok(Vec::new())),
                None,
                None,
                None,
            )),
            Rc::new(LearningStatsTool::new(None, None)),
            Rc::new(BrowserAutomationTool::new(sb_browser::playwright::product_deps()).unwrap()),
        ];
        for tool in tools {
            let name = format!("itself {}", tool.name());
            let case = cases.iter().find(|c| c.name == name).unwrap();
            let Outcome::Ok(expected) = &case.expect else {
                panic!("{name}: {:?}", case.expect);
            };
            let answer = tool
                .execute_raw(&Value::Undefined, &ToolContext::default())
                .unwrap_or_else(|| panic!("{name} does not take it"))
                .await;
            let mut got = Object::new();
            match answer {
                Ok(result) => {
                    got.insert("content", result.content);
                    got.insert("isError", result.is_error == Some(true));
                }
                Err(error) => {
                    got.insert("thrown", error.name.as_str());
                    got.insert("message", error.message.as_str());
                }
            }
            assert_eq!(first_difference(expected, &got.into()), None, "{name}");
        }
    })
    .unwrap();
}
