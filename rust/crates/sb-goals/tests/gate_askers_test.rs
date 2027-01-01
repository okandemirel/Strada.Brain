//! `goals/gate-askers.test.ts`: every `[STRADA …]` refusal has a ledger row naming the sentence
//! that asks for what the gate judges before it refuses. It reads the Rust crates' sources: the
//! planner's prompt is here, the worker's knowledge in `sb-prompt` and the module-create tool in
//! `sb-unity`.
//!
//! Contract: docs/contracts/gate-needs-an-asker.md, rule every-gate-has-an-asker.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const DECOMPOSER: &str = "sb-goals/src/goals/decompose/prompt_text.rs";
const KNOWLEDGE: &str = "sb-prompt/src/agents/context/strada_knowledge";
const MODULE_TOOL: &str = "sb-unity/src/agents/tools/strada/texts/module.description.txt";

enum Row {
    Asker(&'static str, &'static str),
    /// No asker: `repair` (the gate's own message is the instruction) or `review`.
    NoAsker,
}

use Row::{Asker, NoAsker};

const LEDGER: &[(&str, Row)] = &[
    (
        "[STRADA SPEC SCOPE]",
        Asker(
            DECOMPOSER,
            "Read the design for its shape and plan to that shape",
        ),
    ),
    (
        "[STRADA MODULE INCOMPLETE]",
        Asker(MODULE_TOOL, "Generates: ModuleConfig, asmdef"),
    ),
    ("[STRADA DUPLICATE ASSEMBLY]", NoAsker), // repair
    (
        "[STRADA NO CAMERA]",
        Asker(DECOMPOSER, "Say what the scene contains — camera"),
    ),
    (
        "[STRADA NOTHING RENDERS]",
        Asker(DECOMPOSER, "Nothing renders by itself"),
    ),
    (
        "[STRADA SERVICE UNREGISTERED]",
        Asker(DECOMPOSER, "Plan the registration with the service"),
    ),
    (
        "[STRADA REIMPLEMENTED]",
        Asker(
            DECOMPOSER,
            "Build WITH Strada.Core, not merely started by it",
        ),
    ),
    (
        "[STRADA REFERENCE DANGLING]",
        Asker(
            KNOWLEDGE,
            "NEVER hand-write a .unity scene or a .asset file",
        ),
    ),
    (
        "[STRADA PREFABS UNBOUND]",
        Asker(
            DECOMPOSER,
            "the plan must create its .asset instance and assign the references",
        ),
    ),
    (
        "[STRADA GAME NOT ASSEMBLED]",
        Asker(
            KNOWLEDGE,
            "A ModuleConfig CLASS does nothing until a ModuleConfig ASSET exists for it",
        ),
    ),
    ("[STRADA TEST ASSEMBLY EMPTY]", NoAsker), // repair
    (
        "[STRADA FILE TOO LONG]",
        Asker(KNOWLEDGE, "Keep a file under 200 lines"),
    ),
    (
        "[STRADA MODULE TESTS MISSING]",
        Asker(MODULE_TOOL, "plus Tests/Runtime and Tests/Editor"),
    ),
    (
        "[STRADA ASSETS UNSOURCED]",
        Asker(
            DECOMPOSER,
            "first unity_my_assets (local cache) or unity_my_assets_cloud",
        ),
    ),
    (
        "[STRADA ELEMENT ASSETS MISSING]",
        Asker(DECOMPOSER, "Every visible thing the design names"),
    ),
    (
        "[STRADA NOTHING DRAWN]",
        Asker(DECOMPOSER, "Plan a play-mode capture and read it"),
    ),
    (
        "[STRADA GAME NEVER RUN]",
        Asker(
            DECOMPOSER,
            "a play-mode run that passes with no test filter",
        ),
    ),
    ("[STRADA CONFORMANCE REQUIRED]", NoAsker), // review
];

/// Rows with no asker. Raising this is a decision the diff should show.
const PINNED_NONE: usize = 3;

fn crates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// The source and text files under `path` (or `path` itself), test files left out.
fn sources(path: &Path, out: &mut Vec<PathBuf>) {
    if path.is_dir() {
        for entry in std::fs::read_dir(path).unwrap() {
            sources(&entry.unwrap().path(), out);
        }
        return;
    }
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let test = name == "tests.rs" || name.ends_with("_test.rs") || name.ends_with("_tests.rs");
    if (name.ends_with(".rs") || name.ends_with(".txt")) && !test {
        out.push(path.to_owned());
    }
}

/// A file's lines, comment lines dropped (a sentence in a comment asks nobody), and the lines a
/// Rust string continues over joined.
fn code_of(file: &Path) -> String {
    let text = std::fs::read_to_string(file).unwrap();
    if file.extension().is_some_and(|e| e == "txt") {
        return text;
    }
    let kept: Vec<&str> = text
        .lines()
        .filter(|line| {
            let line = line.trim_start();
            !(line.starts_with("//") || line.starts_with("/*") || line.starts_with('*'))
        })
        .collect();
    let mut out = String::new();
    let mut continued = false;
    for line in kept {
        let line = if continued { line.trim_start() } else { line };
        continued = line.ends_with('\\') && !line.ends_with("\\\\");
        if continued {
            out.push_str(line.strip_suffix('\\').unwrap_or(line));
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn code_text(asker: &str) -> String {
    let mut files = Vec::new();
    sources(&crates().join(asker), &mut files);
    assert!(!files.is_empty(), "no source at {asker}");
    files.iter().map(|f| code_of(f)).collect()
}

/// Every `\[STRADA [A-Z][A-Z0-9 _-]+\]` in `line`.
fn tags(line: &str) -> Vec<String> {
    line.split("[STRADA ")
        .skip(1)
        .filter_map(|rest| {
            let (name, _) = rest.split_once(']')?;
            let tail = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || " _-".contains(c);
            let mut chars = name.chars();
            (chars.next()?.is_ascii_uppercase()
                && chars.clone().next().is_some()
                && chars.all(tail))
            .then(|| format!("[STRADA {name}]"))
        })
        .collect()
}

fn gate_tags_in_source() -> BTreeMap<String, Vec<String>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(crates()).unwrap() {
        let src = entry.unwrap().path().join("src");
        if src.is_dir() {
            sources(&src, &mut files);
        }
    }
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for file in files {
        for tag in code_of(&file).lines().flat_map(tags) {
            let shown = file.to_string_lossy().into_owned();
            let in_files = found.entry(tag).or_default();
            if !in_files.contains(&shown) {
                in_files.push(shown);
            }
        }
    }
    assert!(!found.is_empty(), "the scan found no gate at all");
    found
}

#[test]
fn every_strada_refusal_in_the_source_has_a_ledger_row() {
    let missing: Vec<String> = gate_tags_in_source()
        .into_iter()
        .filter(|(tag, _)| !LEDGER.iter().any(|(row, _)| row == tag))
        .map(|(tag, files)| format!("{tag} (raised in {})", files.join(", ")))
        .collect();
    assert_eq!(
        missing,
        Vec::<String>::new(),
        "add a row: which prompt sentence asks the plan for what this gate judges?"
    );
}

#[test]
fn every_ledger_row_still_names_a_gate_the_source_raises() {
    let tags = gate_tags_in_source();
    let gone: Vec<&str> = LEDGER
        .iter()
        .map(|(tag, _)| *tag)
        .filter(|tag| !tags.contains_key(*tag))
        .collect();
    assert_eq!(
        gone,
        Vec::<&str>::new(),
        "a removed or renamed gate: delete or rename its row"
    );
}

#[test]
fn every_asker_sentence_is_still_in_the_prompt_or_tool_text_it_is_credited_to() {
    let lost: Vec<String> = LEDGER
        .iter()
        .filter_map(|(tag, row)| match row {
            Asker(asker, phrase) if !code_text(asker).contains(phrase) => {
                Some(format!("{tag}: \"{phrase}\" not in {asker}"))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        lost,
        Vec::<String>::new(),
        "the sentence that asked for this gate was edited away — restore it or credit the new one"
    );
}

#[test]
fn rows_without_an_asker_stay_few_and_visible() {
    let none = LEDGER
        .iter()
        .filter(|(_, row)| matches!(row, NoAsker))
        .count();
    assert_eq!(none, PINNED_NONE);
}
