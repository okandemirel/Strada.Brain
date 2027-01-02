//! The source-reading cases of `agent-core/engine/phase-write-access.test.ts` (unit W12-APP2,
//! F57.2): who may read what the model made or what was refused. Each reads the Rust that ports
//! the same lines.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::path::Path;

const RUNNER: &str = "sb-engine/src/agent_core/runner/v2_agent_runner";
const TOOL_TURN: &str = "sb-engine/src/agent_core/engine/tool_turn/execute.rs";
const LOOP_SHARED: &str = "sb-turn/src/agents/orchestrator_loop_shared.rs";
const PRODUCER: &str = "sb-kernel/src/agent_core/engine/phase_write_access.rs";

fn crates() -> String {
    format!("{}/..", env!("CARGO_MANIFEST_DIR"))
}

/// Every product source under `path` (a file or a folder below `rust/crates`), by its path.
fn sources(path: &str, into: &mut Vec<String>) {
    let full = format!("{}/{path}", crates());
    if Path::new(&full).is_dir() {
        for entry in std::fs::read_dir(&full).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            sources(&format!("{path}/{name}"), into);
        }
    } else if path.ends_with(".rs") && !path.ends_with("tests.rs") {
        into.push(path.to_owned());
    }
}

/// The code lines (comment lines left out) of `path` that `wanted` picks, trimmed.
fn lines(path: &str, wanted: impl Fn(&str) -> bool) -> Vec<String> {
    let mut files = Vec::new();
    sources(path, &mut files);
    assert!(!files.is_empty(), "{path} moved; this measures nothing");
    files.sort();
    files
        .iter()
        .flat_map(|file| {
            std::fs::read_to_string(format!("{}/{file}", crates()))
                .unwrap()
                .lines()
                .map(str::trim)
                .filter(|line| !line.starts_with("//") && wanted(line))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect()
}

/// `line` reads the member `name` of something.
fn reads(line: &str, name: &str) -> bool {
    line.split(&format!(".{name}"))
        .skip(1)
        .any(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
}

fn reads_raw(line: &str) -> bool {
    // `.refusal(&call.id)` asks the split for one call's refusal.
    reads(line, "as_made")
        || reads(line, "refusals")
        || (line.contains(".refusal(&") && line.contains(".id)"))
}

/// Each named reader is on exactly its number of lines, and no other line is there.
fn only(lines: &[String], readers: &[(&str, usize)], of: &str) {
    let mut left = lines.to_vec();
    for &(key, count) in readers {
        let found = lines.iter().filter(|line| line.contains(key)).count();
        assert_eq!(found, count, "{of}: a named reader moved or went: {key}");
        left.retain(|line| !line.contains(key));
    }
    assert!(
        left.is_empty(),
        "{of}: a new reader of a refused call: {left:#?}"
    );
}

#[test]
fn nothing_but_the_session_and_the_daemon_log_reads_what_the_model_made_or_what_was_refused() {
    let named: BTreeMap<&str, &[(&str, usize)]> = BTreeMap::from([
        (
            "sb-engine/src/agent_core/runner/v2_agent_runner/step_loop.rs",
            &[
                // A turn that made any call goes through the tool turn.
                ("if !calls.as_made.is_empty() {", 2),
                // The daemon log counts the refused writes and names them.
                ("if calls.refusals.is_empty() {", 1),
                (".as_made", 3),
                (".filter(|call| calls.refusal(&call.id).is_some())", 1),
            ][..],
        ),
        (
            TOOL_TURN,
            // The session answers every call the model made, a refused one by its refusal.
            &[(".as_made", 1), ("split.refusal(&call.id)", 1)][..],
        ),
        (
            LOOP_SHARED,
            // The calls the model made, or those given when nothing was split; a failed batch
            // still answers every call.
            &[
                ("|s| s.as_made.clone()", 1),
                ("split.into_iter().flat_map(|s| s.refusals)", 1),
            ][..],
        ),
    ]);
    let mut files = Vec::new();
    for entry in std::fs::read_dir(crates()).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        if Path::new(&format!("{}/{name}/src", crates())).is_dir() {
            sources(&format!("{name}/src"), &mut files);
        }
    }
    let mut seen = 0;
    // The original looks through `src/`: what ports `scripts/` is not part of it.
    files.retain(|file| !file.starts_with("sb-devtools/src/scripts/"));
    for file in files.iter().filter(|file| *file != PRODUCER) {
        let found = lines(file, reads_raw);
        match named.get(file.as_str()) {
            Some(readers) => {
                seen += 1;
                only(&found, readers, file);
            }
            None => assert!(found.is_empty(), "{file}: a new reader: {found:#?}"),
        }
    }
    assert_eq!(
        seen,
        named.len(),
        "a file with a named reader moved or went"
    );
    // The assistant turn carries every call the model made.
    let carried = lines(LOOP_SHARED, |line| line.contains("as_made.iter()"));
    assert_eq!(
        carried,
        ["Value::Array(as_made.iter().map(tool_call_value).collect()),"]
    );
}

#[test]
fn the_spine_reads_a_turns_raw_call_list_only_to_split_it_and_to_tell_a_truncated_turn() {
    let found = lines(RUNNER, |line| line.contains("response.tool_calls"));
    only(
        &found,
        &[
            ("split_calls_by_phase(&response.tool_calls,", 1),
            ("&& response.tool_calls.is_empty()", 1),
        ],
        RUNNER,
    );
    // The second is the shape of a truncated turn.
    let packed: String = lines(RUNNER, |_| true)
        .concat()
        .split_whitespace()
        .collect();
    assert!(packed.contains("StopReason::MaxTokens&&response.tool_calls.is_empty()"));
}

#[test]
fn the_tool_turn_takes_its_calls_from_the_split_and_everything_after_reads_the_calls_that_run() {
    assert_eq!(
        lines(TOOL_TURN, |line| line.starts_with("calls:")),
        ["calls: _,"]
    );
    assert_eq!(
        lines(TOOL_TURN, |line| line.starts_with("let tool_calls =")),
        ["let tool_calls = split.runnable.clone();"]
    );
    // The plan-review count, the tool events and the port's tool turn take the calls that run.
    assert_eq!(
        lines(RUNNER, |line| line.starts_with("tool_call_count:")),
        ["tool_call_count: calls.runnable.len() as f64,"]
    );
    assert_eq!(
        lines(RUNNER, |line| line.contains("EmittableEvent::ToolStarted")).len(),
        1
    );
    assert_eq!(
        lines(RUNNER, |line| line.starts_with("for call in &calls.")),
        ["for call in &calls.runnable {"]
    );
    assert_eq!(
        lines(RUNNER, |line| line.starts_with("calls: calls.")),
        ["calls: calls.runnable.clone(),"]
    );
}
