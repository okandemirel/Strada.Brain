//! The cases recorded from the original's git, self-report and personality tools, replayed.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod w6t2_git_support;
mod w6t2_report_support;

use std::path::Path;

use sb_js::json::Value;
use sb_replay::{Case, Outcome, assert_replay};
use sb_tools::agents::tools::create_personality::CreatePersonalityTool;
use sb_tools::agents::tools::learning_stats::LearningStatsTool;
use sb_tools::agents::tools::switch_personality::SwitchPersonalityTool;

use w6t2_git_support::{FakeGit, get_str, git_tool, object, run_git_scenario, text};
use w6t2_report_support::{Log, agent_status, ring, run_limiter, run_report_scenario, run_section};

fn describe(name: &str) -> Value {
    use sb_contracts::agents::tools::tool_core_interface::IToolBase;
    let meta = |tool: &dyn IToolBase| {
        object(vec![
            ("name", text(tool.name())),
            ("description", text(tool.description())),
            ("inputSchema", Value::Object(tool.input_schema())),
        ])
    };
    match name {
        "agent_status" => {
            let status = object(vec![("snapshot", object(vec![]))]);
            meta(&agent_status(&status, &Log::default()))
        }
        "learning_stats" => meta(&LearningStatsTool::default()),
        "switch_personality" => meta(&SwitchPersonalityTool),
        "create_personality" => meta(&CreatePersonalityTool),
        git => {
            let host = FakeGit::new(Vec::new(), None, false);
            let tool = git_tool(git, host);
            meta(tool.as_ref())
        }
    }
}

fn run(case: &Case) -> Outcome {
    let input = case.input.clone();
    match case.op.as_str() {
        "meta" => Outcome::ok(describe(&get_str(&input, "tool").unwrap())),
        "git" => Outcome::ok(sb_rt::run(async move { run_git_scenario(input).await }).unwrap()),
        "report" => {
            let before = ring();
            let (results, calls) =
                sb_rt::run(async move { run_report_scenario(input).await }).unwrap();
            // The recording lists the logger's lines among the calls; the port's logger keeps
            // them apart, so they are compared as a list of their own.
            let after = ring();
            let lines = after.get(before.len()..).unwrap_or_default().to_vec();
            Outcome::ok(object(vec![
                ("results", Value::Array(results)),
                ("calls", Value::Array(calls)),
                ("logged", Value::Array(lines)),
            ]))
        }
        "limiter" => Outcome::ok(run_limiter(&input)),
        "section" => Outcome::ok(run_section(&input)),
        other => panic!("no op {other}"),
    }
}

fn replay(file: &str) {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-tools/W6-TOOL2/git-report"
    );
    let report = assert_replay(&Path::new(dir).join(file), run);
    assert!(report.total > 0, "no cases in {file}");
}

#[test]
fn recorded_cases_replay() {
    replay("scenarios.json");
}

/// Seeded random calls drawn after the port was written.
#[test]
fn held_out_cases_replay() {
    replay("heldout.json");
}
