//! W12-NULL1: `null` handed to the tools that count a call before they read it, replayed against
//! the original's own (`fixtures/sb-agent/W12-NULL1/tools.ts`).

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::Value;
use sb_records::dashboard::metrics::{DashboardSnapshot, MemoryStats};
use sb_replay::Outcome;
use sb_tools::agents::tools::agent_status::{AgentStatusTool, SnapshotSource};
use sb_tools::agents::tools::learning_stats::LearningStatsTool;

/// What the first, tenth, eleventh and twelfth of twelve calls came to.
fn twelve(tool: Rc<dyn ITool>) -> Vec<(bool, String)> {
    sb_rt::run(async move {
        let mut said = Vec::new();
        for _ in 0..12 {
            let answered = tool
                .execute_raw(&Value::Null, &ToolContext::default())
                .unwrap()
                .await;
            said.push(match answered {
                Ok(result) => (false, result.content.to_string_lossy()),
                Err(error) => (true, error.message),
            });
        }
        [0, 9, 10, 11].map(|i: usize| said[i].clone()).to_vec()
    })
    .unwrap()
}

/// No snapshot is taken for a `null` input: the read fails first.
struct Nothing;

impl SnapshotSource for Nothing {
    fn get_snapshot(&self, _: Option<MemoryStats>) -> Result<DashboardSnapshot, AppError> {
        panic!("a null input reads no metrics")
    }
}

#[test]
fn a_rate_limited_tool_counts_a_null_call_and_refuses_it_past_the_limit() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-agent/W12-NULL1/tools.json");
    let cases = sb_replay::load_here(&fixture).unwrap();
    let tools: [Rc<dyn ITool>; 2] = [
        Rc::new(AgentStatusTool::new(
            Rc::new(Nothing),
            Box::new(|| Ok(0.0)),
            Box::new(|| Ok(Vec::new())),
            None,
            None,
            None,
        )),
        Rc::new(LearningStatsTool::new(None, None)),
    ];
    for tool in tools {
        let name = format!("{} limited", tool.name());
        let case = cases.iter().find(|c| c.name == name).unwrap();
        let Outcome::Ok(expected) = &case.expect else {
            panic!("{name}: {:?}", case.expect);
        };
        let want: Vec<(bool, String)> = expected
            .as_array()
            .unwrap()
            .iter()
            .map(|said| {
                let thrown = said.get("message");
                let text = thrown.or_else(|| said.get("content"));
                (
                    thrown.is_some(),
                    text.and_then(Value::as_str).unwrap().to_string_lossy(),
                )
            })
            .collect();
        assert_eq!(twelve(tool), want, "{name}");
    }
}
