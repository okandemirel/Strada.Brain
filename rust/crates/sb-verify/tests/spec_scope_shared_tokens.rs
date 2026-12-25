//! `src/agents/autonomy/spec-scope-shared-tokens.test.ts`

use std::fs;

use sb_replay::TempDir;
use sb_verify::agents::autonomy::spec_scope::{SpecCoverageReport, assess_spec_scope};

fn project(rows: &[&str], code: &str) -> TempDir {
    let root = TempDir::new().expect("tmp");
    fs::create_dir_all(root.join("docs")).expect("mkdir");
    let rows: Vec<String> = rows
        .iter()
        .enumerate()
        .map(|(i, row)| format!("| Cave {} | {row} | effect |", i + 1))
        .collect();
    fs::write(
        root.join("docs/GDD.md"),
        format!(
            "## Cave features\n\n| Stage | Feature | Effect |\n|---|---|---|\n{}\n",
            rows.join("\n")
        ),
    )
    .expect("write");
    let scripts = root.join("Assets/Modules/M/Scripts");
    fs::create_dir_all(&scripts).expect("mkdir");
    fs::write(format!("{scripts}/Code.cs"), code).expect("write");
    root
}

fn assess(root: &TempDir) -> SpecCoverageReport {
    assess_spec_scope(&root.path(), None, None, None).expect("assess")
}

fn missing(report: &SpecCoverageReport) -> Vec<&str> {
    report.missing.iter().map(|m| m.name.as_str()).collect()
}

#[test]
fn a_base_element_its_variant_and_a_two_letter_element_are_all_found() {
    let root = project(
        &["Gate", "Gate (two-way)", "Ox"],
        "public class Gate {}\npublic class GateTwoWay {}\npublic class Ox {}",
    );
    let report = assess(&root);
    assert_eq!(report.scheduled, 3);
    assert!(report.missing.is_empty(), "{:?}", report.missing);
}

#[test]
fn the_variants_class_does_not_stand_in_for_the_base_element() {
    let root = project(&["Gate", "Gate (two-way)"], "public class GateTwoWay {}");
    assert_eq!(missing(&assess(&root)), ["Gate"]);
}

#[test]
fn a_two_letter_element_is_not_found_inside_a_longer_word() {
    let root = project(&["Ox"], "public class Box { float ox = 1f; }");
    assert_eq!(missing(&assess(&root)), ["Ox"]);
}
