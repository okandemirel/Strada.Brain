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

use std::collections::BTreeSet;
use std::path::Path;

use sb_js::JsString;
use sb_js::json::{Object, Value, parse, stringify, stringify_pretty};
use sb_log::node_process::host_name;
use sb_testkit::tests::helpers::golden_run_harness::{GoldenOutcome, install_root, repository};

use mask::Mask;

/// The name of the machine the original's runs were recorded on.
const RECORDED_ON: &str = "vm";

/// The runs of the recording `file`.
fn recording(file: &str) -> Vec<Value> {
    let path = repository()
        .join("rust/fixtures/sb-testkit/W10-ITG2")
        .join(file);
    let runs = parse(&sb_replay::read_to_string(path).unwrap()).unwrap();
    runs.as_array().unwrap().to_vec()
}

/// The run `name` among `runs`.
fn recorded(runs: &[Value], name: &str) -> Value {
    runs.iter()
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
        (install_root(sandbox), "<repo>"),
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
const LEFT_OUT_TABLES: [&str; 3] = ["digest_state", "solutions", "evolution_proposals"];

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

fn message_of(line: &Value) -> String {
    line.as_object()
        .and_then(|o| o.get("message"))
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

/// The framework sync's line, and the first line of the knowledge vault. Each is said by work the
/// boot started and does not wait for, and the recordings of the original do not agree on its
/// place: an import takes longer the first time a process makes it. The port must say it at one
/// of the places the recordings say it ([`recorded_places`]).
const PLACED: [&str; 2] = ["Framework Knowledge Layer synced", "[vault knowledge:"];

/// What is said beside the boot: the lines of [`PLACED`], and a vault's "async init complete",
/// which comes when its watcher is up and whose place in the original differs from run to run:
/// it goes by how long the boot takes beside the index. Among themselves the vaults' lines are
/// in one order in every recording ([`vaults_indexed`]). Every other line is compared in its
/// place.
fn beside_the_boot(line: &Value) -> bool {
    let message = message_of(line);
    message.starts_with("[vault] async init complete")
        || PLACED.iter().any(|placed| message.starts_with(placed))
}

/// The kinds of the vaults whose index is done, in the order they are said.
fn vaults_indexed(run: &Value) -> Vec<String> {
    let lines = run.as_object().and_then(|o| o.get("logged"));
    lines
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|line| {
            let message = message_of(line);
            let id = message.strip_prefix("[vault] async init complete for ")?;
            Some(id.split(':').next().unwrap_or_default().to_owned())
        })
        .collect()
}

/// The line of the boot after which `placed` is said.
fn place(run: &Value, placed: &str) -> Option<String> {
    let lines = run.as_object()?.get("logged")?.as_array()?;
    let at = lines
        .iter()
        .position(|line| message_of(line).starts_with(placed))?;
    let before = lines[..at].iter().rfind(|line| !beside_the_boot(line))?;
    Some(message_of(before))
}

/// Where the original says `placed`, over all the recordings.
fn recorded_places(placed: &str) -> BTreeSet<String> {
    let mut runs = recording("golden.json");
    runs.extend(recording("heldout.json"));
    runs.iter().filter_map(|run| place(run, placed)).collect()
}

/// The original says this once a process, and the recorder ran several runs in one: where the
/// recording of a run does not hold it, it is not asked of the port, whose runs each have their own.
const ONCE_A_PROCESS: &str =
    "Session persistence is off because memory is disabled; conversations are not saved to disk";

fn says_it_once(line: &Value) -> bool {
    message_of(line) == ONCE_A_PROCESS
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
#[allow(dead_code)]
pub fn compare(name: &str, outcome: &GoldenOutcome) {
    compare_with("golden.json", name, outcome);
}

/// The run compared with the run `name` of the recording `file`.
pub fn compare_with(file: &str, name: &str, outcome: &GoldenOutcome) {
    let run = recorded(&recording(file), name);
    let expected = normalized(
        &without_left_out(&run),
        Mask::new(Vec::new(), RECORDED_ON.into()),
    );
    // Taken once: reading a database leaves files beside it.
    let left = dump::dump(name, outcome);
    let actual = normalized(&left, Mask::new(folders(outcome), host_name()));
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
    let (said, recorded) = (vaults_indexed(&left), vaults_indexed(&run));
    if said != recorded {
        differences.push(format!(
            "the vaults' indexes are done in the order {said:?}, the original's {recorded:?}"
        ));
    }
    for placed in PLACED {
        let places = recorded_places(placed);
        let found = place(&left, placed);
        if !found.as_ref().is_some_and(|at| places.contains(at)) {
            differences.push(format!(
                "\"{placed}\" is said after {found:?}, which the original does after {places:?}"
            ));
        }
    }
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
