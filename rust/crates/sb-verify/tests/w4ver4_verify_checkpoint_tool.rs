//! `src/agents/autonomy/verify-checkpoint-tool.test.ts`: the verify checkpoint has to name a
//! tool the run can reach.

#![allow(clippy::unwrap_used)]

use sb_js::json::Object;
use sb_verify::agents::autonomy::task_planner::{TaskPlanner, TaskPlannerOptions};

fn planner(build_tool_name: Option<&str>) -> TaskPlanner {
    TaskPlanner::new(TaskPlannerOptions {
        iteration_budget: Some(100.0),
        build_tool_name: build_tool_name.map(str::to_owned),
    })
}

/// Enough mutations to trip the checkpoint, with no verification in between.
fn trip_checkpoint(planner: &mut TaskPlanner) {
    for i in 0..6 {
        let mut input = Object::new();
        input.insert("path", format!("Assets/Modules/A/F{i}.cs").as_str());
        planner.track_tool_call("file_write", false, Some(&input), None, None);
    }
}

fn injection(planner: &TaskPlanner) -> String {
    planner.get_state_injection().to_string_lossy()
}

#[test]
fn names_the_headless_one_by_default() {
    // The default is the Unity project shape: no solution, no Editor open.
    let mut planner = planner(None);
    trip_checkpoint(&mut planner);
    let injection = injection(&planner);
    assert!(injection.contains("[VERIFY]"));
    assert!(injection.contains("unity_verify_change"));
    assert!(!injection.contains("dotnet_build"));
}

#[test]
fn names_dotnet_build_when_the_caller_says_there_is_a_solution() {
    let mut planner = planner(Some("dotnet_build"));
    trip_checkpoint(&mut planner);
    assert!(injection(&planner).contains("dotnet_build"));
}

#[test]
fn stops_asking_once_the_named_tool_has_run() {
    let mut planner = planner(None);
    trip_checkpoint(&mut planner);
    assert!(injection(&planner).contains("[VERIFY]"));
    planner.track_tool_call(
        "unity_verify_change",
        false,
        Some(&Object::new()),
        None,
        None,
    );
    assert!(!injection(&planner).contains("[VERIFY]"));
}
