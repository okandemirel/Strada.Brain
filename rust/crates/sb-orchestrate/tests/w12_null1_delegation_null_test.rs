//! W12-NULL1: `null` handed to the delegation tools, replayed against the original's own
//! (`fixtures/sb-agent/W12-NULL1/tools.ts`).

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::rc::Rc;

use sb_contracts::agents::multi::delegation::delegation_types::{
    DelegationRequest, DelegationResult, DelegationTypeConfig, ModelTier,
};
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::Value;
use sb_orchestrate::agents::multi::delegation::delegation_tool::{
    DelegationParent, DelegationTool, Delegator,
};
use sb_orchestrate::agents::multi::delegation::swarm_tool::SwarmTool;
use sb_replay::Outcome;

struct NeverAsked;

impl Delegator for NeverAsked {
    fn delegate(
        self: Rc<Self>,
        _request: DelegationRequest,
    ) -> LocalFuture<'static, Result<DelegationResult, AppError>> {
        panic!("a null input is delegated to nobody")
    }
}

#[test]
fn a_delegation_tool_answers_null_as_the_original_does() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-agent/W12-NULL1/tools.json");
    let cases: Vec<_> = sb_replay::load_here(&fixture)
        .unwrap()
        .into_iter()
        .filter(|c| c.op == "delegation" && c.input.get("input") == Some(&Value::Null))
        .collect();
    assert_eq!(cases.len(), 2);
    let kind = DelegationTypeConfig {
        name: "research".to_owned(),
        tier: ModelTier::Cheap,
        timeout_ms: 1000.0,
        max_iterations: 1.0,
        system_prompt: None,
    };
    let parent = || DelegationParent::Id("p".to_owned());
    let tools: [Rc<dyn ITool>; 2] = [
        Rc::new(DelegationTool::new(
            kind.clone(),
            Rc::new(NeverAsked),
            parent(),
            1.0,
        )),
        Rc::new(SwarmTool::new(
            vec![kind],
            Rc::new(NeverAsked),
            parent(),
            1.0,
            3.0,
        )),
    ];
    sb_rt::run(async move {
        for case in &cases {
            let Outcome::Ok(expected) = &case.expect else {
                panic!("{}: {:?}", case.name, case.expect);
            };
            let name = case.input.get("tool").and_then(Value::as_str).unwrap();
            let tool = tools.iter().find(|t| *name == t.name().as_str()).unwrap();
            let answered = tool
                .execute_raw(&Value::Null, &ToolContext::default())
                .unwrap()
                .await;
            let (said, thrown) = match answered {
                Ok(result) => (result.content.to_string_lossy(), false),
                Err(error) => (error.message, true),
            };
            let want = expected.get("message").or_else(|| expected.get("content"));
            assert_eq!(
                (
                    want.and_then(Value::as_str).unwrap().to_string_lossy(),
                    thrown
                ),
                (said, expected.get("message").is_some()),
                "{}",
                case.name
            );
        }
    })
    .unwrap();
}
