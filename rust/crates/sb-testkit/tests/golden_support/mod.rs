//! What the golden run tests share: the comparison of a run with the recording of the original's
//! run of the same case (`fixtures/sb-testkit/W10-ITG2`).

// Each test binary uses its own part of what is shared.
#[allow(dead_code)]
pub mod check_tool;
#[allow(dead_code)]
pub mod dump;
mod mask;
#[allow(dead_code)]
pub mod script;

use std::path::Path;

use sb_js::json::{Object, Value, parse, stringify, stringify_pretty};
use sb_testkit::tests::helpers::golden_run_harness::{GoldenOutcome, repository};

use mask::Mask;

/// The run `name` of the recording.
fn recorded(name: &str) -> Value {
    let path = repository().join("rust/fixtures/sb-testkit/W10-ITG2/golden.json");
    let runs = parse(&sb_replay::read_to_string(path).unwrap()).unwrap();
    runs.as_array()
        .unwrap()
        .iter()
        .find(|run| {
            run.as_object()
                .and_then(|o| o.get("name"))
                .and_then(Value::as_str)
                .is_some_and(|n| n.to_string_lossy() == name)
        })
        .unwrap_or_else(|| panic!("the recording has no run {name}"))
        .clone()
}

/// The run's folders as the recorder marks them, in each spelling a path of theirs can take
/// (a temporary folder is a link on macOS).
fn folders(outcome: &GoldenOutcome) -> Vec<(String, &'static str)> {
    let project = Path::new(&outcome.project);
    let run = project.parent().unwrap();
    let sandbox = run.parent().unwrap();
    let mut out = Vec::new();
    for (folder, mark) in [
        (project.to_path_buf(), "<project>"),
        (Path::new(&outcome.lease_root).to_path_buf(), "<leases>"),
        (run.join("memory"), "<memory>"),
        (run.to_path_buf(), "<run>"),
        (sandbox.to_path_buf(), "<sandbox>"),
        (repository(), "<repo>"),
    ] {
        let text = folder.to_string_lossy().into_owned();
        // `/private/var/...` first: it holds the other spelling.
        if let Some(short) = text.strip_prefix("/private") {
            out.push((text.clone(), mark));
            out.push((short.to_owned(), mark));
        } else {
            out.push((format!("/private{text}"), mark));
            out.push((text, mark));
        }
    }
    out
}

/// The tables of the original that nothing reads and the port does not make
/// (`RECORD-W4-REC1.md` of sb-records, `RECORD-W5-LRN1.md` of sb-learning).
const LEFT_OUT_TABLES: [&str; 4] = [
    "digest_state",
    "solutions",
    "evolution_proposals",
    "error_patterns_fts",
];

/// What the recording holds and the port has no place for: the left-out tables, and the
/// session's markers on a user turn, which the provider's typed messages do not carry.
fn without_left_out(run: &Value) -> Value {
    let mut out = run.as_object().unwrap().clone();
    let databases = out.get("databases").and_then(Value::as_object).unwrap();
    let databases: Object = databases
        .iter()
        .map(|(file, tables)| {
            let tables: Object = tables
                .as_object()
                .unwrap()
                .iter()
                .filter(|(name, _)| {
                    let name = name.to_string_lossy();
                    !LEFT_OUT_TABLES.iter().any(|left| name.starts_with(left))
                })
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            (file.clone(), Value::Object(tables))
        })
        .collect();
    out.insert("databases", Value::Object(databases));
    let mut calls = out.get("calls").and_then(Value::as_array).unwrap().to_vec();
    for call in &mut calls {
        let Value::Object(call) = call else { continue };
        let Some(Value::Array(messages)) = call.get_mut("messages") else {
            continue;
        };
        for message in messages {
            if let Value::Object(message) = message {
                message.remove("taskTurn");
                message.remove("systemTurn");
            }
        }
    }
    out.insert("calls", Value::Array(calls));
    Value::Object(out)
}

/// A line of work that runs beside the boot: the two vaults' initialisation and the framework
/// sync, each started and not waited for. Where the lines below land among the boot's differs
/// between runs of the original, whose lazy imports and `mkdir` take longer or shorter; eight
/// recordings put the framework line at four places and the knowledge vault's first line at two.
/// The port has nothing to load and says both earlier than any recording does. Every other line
/// of the vaults is compared in its place.
fn beside_the_boot(line: &Value) -> bool {
    line.as_object()
        .and_then(|o| o.get("message"))
        .and_then(Value::as_str)
        .is_some_and(|m| {
            let m = m.to_string_lossy();
            m.starts_with("[vault] async init complete")
                || m.starts_with("[vault knowledge:")
                || m == "Framework Knowledge Layer synced"
        })
}

/// The original says this once a process, and the recorder ran several runs in one: where the
/// recording of a run does not hold it, it is not asked of the port, whose runs each have their own.
const ONCE_A_PROCESS: &str =
    "Session persistence is off because memory is disabled; conversations are not saved to disk";

fn says_it_once(line: &Value) -> bool {
    line.as_object()
        .and_then(|o| o.get("message"))
        .and_then(Value::as_str)
        .is_some_and(|m| m.to_string_lossy() == ONCE_A_PROCESS)
}

fn without_once_a_process(mut actual: Value, expected: &Value) -> Value {
    let said = expected.as_object().and_then(|o| o.get("logged"));
    if said
        .and_then(Value::as_array)
        .is_some_and(|lines| lines.iter().any(says_it_once))
    {
        return actual;
    }
    if let Value::Object(actual) = &mut actual
        && let Some(Value::Array(lines)) = actual.get_mut("logged")
    {
        lines.retain(|line| !says_it_once(line));
    }
    actual
}

/// A lease is published by writes that run side by side, so the order in which its review lists
/// the files is the order the file system finished them in: eight recordings of the original list
/// the two files of one run in one order five times and in the other three times. The review's
/// changes go by path.
fn with_changes_by_path(name: &str, text: &str) -> Option<String> {
    if !name.ends_with("/review.json") {
        return None;
    }
    let mut review = parse(text).ok()?.as_object()?.clone();
    // Only a review laid out as the original writes it: any other layout is left to differ.
    if stringify_pretty(&Value::Object(review.clone()), "  ").unwrap()
        != text.strip_suffix('\n').unwrap_or(text)
    {
        return None;
    }
    if let Some(Value::Array(changes)) = review.get_mut("changes") {
        changes.sort_by_cached_key(|change| {
            let path = change.as_object().and_then(|o| o.get("path"));
            path.and_then(Value::as_str).map(|p| p.to_string_lossy())
        });
    }
    let end = if text.ends_with('\n') { "\n" } else { "" };
    Some(stringify_pretty(&Value::Object(review), "  ").unwrap() + end)
}

fn reviews_by_path(files: &Value) -> Value {
    let mut files = files.as_object().unwrap().clone();
    let reordered: Vec<(String, String)> = files
        .iter()
        .filter_map(|(name, content)| {
            let name = name.to_string_lossy();
            let text = with_changes_by_path(&name, &content.as_str()?.to_string_lossy())?;
            Some((name, text))
        })
        .collect();
    for (name, text) in reordered {
        files.insert(name.as_str(), text.as_str());
    }
    Value::Object(files)
}

/// One side, masked and split where two strands run at once.
fn normalized(run: &Value, mut mask: Mask) -> Value {
    let run = run.as_object().unwrap();
    let mut out = Object::new();
    for (key, value) in run.iter() {
        let key = key.to_string_lossy();
        match key.as_str() {
            // The test's name in the original; the Rust names are in `ported-tests.txt`.
            "test" => {}
            "project" | "memory" | "leases" => {
                out.insert(key.as_str(), mask.files(&reviews_by_path(value)));
            }
            "logged" => {
                // The strands are compared apart, each as a set.
                let (mut beside, boot): (Vec<Value>, Vec<Value>) = mask
                    .value("", value)
                    .as_array()
                    .unwrap()
                    .iter()
                    .cloned()
                    .partition(beside_the_boot);
                beside.sort_by_cached_key(|line| stringify(line).unwrap());
                out.insert("logged", Value::Array(boot));
                out.insert("loggedBesideTheBoot", Value::Array(beside));
            }
            _ => {
                out.insert(key.as_str(), mask.value("", value));
            }
        }
    }
    Value::Object(out)
}

/// The run compared with the recording of the original's run `name`.
pub fn compare(name: &str, outcome: &GoldenOutcome) {
    let expected = normalized(&without_left_out(&recorded(name)), Mask::new(Vec::new()));
    // Taken once: reading a database leaves files beside it.
    let left = dump::dump(name, outcome);
    let actual = normalized(&left, Mask::new(folders(outcome)));
    let actual = without_once_a_process(actual, &expected);
    // How a difference is looked into.
    if let Ok(folder) = std::env::var("SB_GOLDEN_KEEP") {
        std::fs::write(format!("{folder}/{name}.json"), stringify(&left).unwrap()).unwrap();
        for (side, value) in [("original", &expected), ("rust", &actual)] {
            let text = stringify_pretty(value, " ").unwrap();
            std::fs::write(format!("{folder}/{name}.{side}.masked"), text).unwrap();
        }
    }
    let (expected, actual) = (expected.as_object().unwrap(), actual.as_object().unwrap());
    let mut differences = Vec::new();
    for (key, value) in expected.iter() {
        let absent = Value::Undefined;
        let found = actual.get(key.clone()).unwrap_or(&absent);
        if let Some(difference) = sb_replay::first_difference(value, found) {
            differences.push(format!("{}: {difference}", key.to_string_lossy()));
        }
    }
    assert!(
        differences.is_empty(),
        "the run {name} differs from the original's:\n{}",
        differences.join("\n")
    );
}
