//! `src/team-memory.test.ts`, case by case under the original names.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};

use sb_devtools::scripts::memory_index::{self as mi, Entry};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn read(rel: &str) -> String {
    fs::read_to_string(repo().join(rel)).unwrap()
}

const SECTIONS: &str = "## Context\nWhy.\n## Decision\nWhat.\n## Rejected alternatives\n- **Another way.** It failed for a stated reason.\n## Consequences\nThen.\n";

const BASE: [(&str, &str); 10] = [
    ("id", "x"),
    ("kind", "decision"),
    ("tier", "1"),
    ("status", "active"),
    ("topics", "[\"process\"]"),
    ("paths", "[\"src/**\"]"),
    ("purpose", "\"Stop a thing.\""),
    ("summary", "\"A thing was decided\""),
    ("decided_on", "2026-01-02"),
    ("conflicts_with", "[]"),
];

fn entry(file: &str, over: &[(&str, &str)], body: &str) -> Entry {
    let mut fields = BASE.to_vec();
    for (key, value) in over {
        match fields.iter_mut().find(|(own, _)| own == key) {
            Some(field) => field.1 = value,
            None => fields.push((key, value)),
        }
    }
    let lines: Vec<String> = fields.iter().map(|(k, v)| format!("{k}: {v}")).collect();
    mi::parse_entry(&format!("---\n{}\n---\n{body}", lines.join("\n")), file).unwrap()
}

fn problems(entries: &[Entry]) -> Vec<String> {
    let topics = ["process".to_owned(), "evidence".to_owned()];
    mi::validate(entries, &topics)
        .unwrap()
        .iter()
        .map(sb_js::JsString::to_string_lossy)
        .collect()
}

#[test]
fn every_entry_is_valid_and_both_derived_files_match_what_the_entries_produce() {
    let memory = repo().join("docs/memory");
    let derived = mi::derive(memory.to_str().unwrap()).unwrap();
    assert!(derived.problems.is_empty());
    assert_eq!(read("docs/memory/CORE.md"), derived.core.to_string_lossy());
    assert_eq!(
        read("docs/memory/INDEX.md"),
        derived.index.to_string_lossy()
    );
}

#[test]
fn core_md_stays_within_40_lines() {
    assert_eq!(mi::CORE_LINE_LIMIT, 40);
    let core = read("docs/memory/CORE.md");
    assert!(sb_js::trim_end(&core).split('\n').count() <= mi::CORE_LINE_LIMIT);
}

#[test]
fn agents_md_tells_every_agent_to_read_core_md_and_points_at_the_policy() {
    let agents = read("AGENTS.md");
    assert!(agents.contains("docs/memory/CORE.md"));
    assert!(agents.contains("docs/memory/POLICY.md"));
}

#[test]
fn accepts_a_well_formed_entry() {
    assert!(problems(&[entry("2026-01-02-x.md", &[], SECTIONS)]).is_empty());
}

#[test]
fn refuses_an_entry_whose_rejected_alternatives_are_empty_that_section_is_the_point() {
    let thin = SECTIONS.replace("- **Another way.** It failed for a stated reason.\n", "\n");
    assert_eq!(
        problems(&[entry("2026-01-02-x.md", &[], &thin)]),
        [
            "2026-01-02-x.md: Rejected alternatives is empty — list what was rejected, or say why nothing was"
        ]
    );
}

#[test]
fn refuses_an_unregistered_topic_a_tier_0_entry_with_no_reason_and_a_misnamed_file() {
    let over = [("topics", "[\"vibes\"]"), ("tier", "0")];
    let found = problems(&[entry("2026-01-02-y.md", &over, SECTIONS)]);
    for want in [
        "2026-01-02-y.md: file name must end with -x.md",
        "2026-01-02-y.md: tier 0 needs a tier_reason",
        "2026-01-02-y.md: topic vibes is not in topics.yaml",
    ] {
        assert!(found.iter().any(|p| p == want), "{found:?}");
    }
}

#[test]
fn refuses_a_contradiction_recorded_on_one_side_only_no_silent_conflicts() {
    let a = entry(
        "2026-01-02-a.md",
        &[("id", "a"), ("conflicts_with", "[\"b\"]")],
        SECTIONS,
    );
    let b = entry("2026-01-02-b.md", &[("id", "b")], SECTIONS);
    assert_eq!(
        problems(&[a, b]),
        ["2026-01-02-a.md: conflict with b is not recorded on both sides"]
    );
}

/// A prototype with a `__proto__` key of its own shadows the setter: the next line does not
/// replace the prototype.
#[test]
fn a_prototype_with_its_own_proto_key_is_not_replaced() {
    let text = "---\n__proto__: {\"__proto__\": 1, \"id\": \"first\"}\n__proto__: {\"id\": \"second\"}\n---\nb";
    let entry = mi::parse_entry(text, "f.md").unwrap();
    let id = entry.fields.get("id").as_str().unwrap().to_string_lossy();
    assert_eq!(id, "first");
}
