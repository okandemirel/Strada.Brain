//! The case of `agent-core/engine/accounting.run-budget.test.ts` that `sb-engine` left until the
//! delegation manager was here: every place that creates a run `Budget` is pinned, with what
//! brings its spend to it.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn crates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// How many lines of the product sources under `dir` call `create_budget`.
fn count(dir: &Path, sites: &mut BTreeMap<String, usize>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            // A folder of test modules, as a `_tests.rs` file is.
            if !name.ends_with("_tests") {
                count(&path, sites);
            }
            continue;
        }
        if !name.ends_with(".rs") || name.ends_with("_tests.rs") || name == "tests.rs" {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        // A unit test module stands at the end of its file.
        let product = text.split("#[cfg(test)]\nmod ").next().unwrap();
        let calls = product
            .lines()
            .map(str::trim_start)
            .filter(|line| !line.starts_with("//") && !line.contains("fn create_budget"))
            .filter(|line| line.contains("create_budget("))
            .count();
        if calls > 0 {
            let file = path.strip_prefix(crates()).unwrap();
            sites.insert(file.to_string_lossy().replace('\\', "/"), calls);
        }
    }
}

#[test]
fn every_place_that_creates_a_run_budget_is_pinned_with_the_scope_or_parent_link_its_spend_arrives_through()
 {
    let mut sites = BTreeMap::new();
    for entry in std::fs::read_dir(crates()).unwrap() {
        let source = entry.unwrap().path().join("src");
        if source.is_dir() {
            count(&source, &mut sites);
        }
    }
    let manager = "sb-orchestrate/src/agents/multi/delegation/delegation_manager";
    // The file, its calls, and where its spend arrives.
    let producers: [(String, usize, String, &str); 4] = [
        (
            "sb-kernel/src/agent_core/control/control_plane.rs".to_owned(),
            2,
            "sb-engine/src/agent_core/runner/v2_agent_runner/run_lifecycle.rs".to_owned(),
            "with_run_budget_async(Some(budget)",
        ),
        (
            "sb-engine/src/agents/orchestrator_supervisor_budget.rs".to_owned(),
            1,
            "sb-engine/src/agents/orchestrator_supervisor_budget.rs".to_owned(),
            "with_run_budget(Some(budget.clone()), || work(budget))",
        ),
        (
            format!("{manager}/admission.rs"),
            1,
            format!("{manager}/delegation_run.rs"),
            "slice: budget.carve_child(1.0, 1.0),\n            parent: budget.clone(),",
        ),
        (
            "sb-kernel/src/agent_core/control/budget.rs".to_owned(),
            1,
            "sb-kernel/src/agent_core/control/budget.rs".to_owned(),
            "parent: holder,",
        ),
    ];
    let pinned: BTreeMap<String, usize> = producers
        .iter()
        .map(|(file, calls, ..)| (file.clone(), *calls))
        .collect();
    assert_eq!(
        sites, pinned,
        "a new run Budget: open its scope around the work it pays for, or spend it only through child runs"
    );
    for (file, _, evidence, text) in producers {
        let source = std::fs::read_to_string(crates().join(&evidence)).unwrap();
        assert!(
            source.contains(text),
            "{file}: no longer true in {evidence}"
        );
    }
}
