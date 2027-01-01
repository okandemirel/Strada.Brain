//! `src/governance.test.ts`. Contract: docs/contracts/governance.md, rule
//! governed-change-says-why. The checker is `cargo xtask test-integrity`.

#![allow(clippy::unwrap_used)]

mod checks_common;

use xtask::test_integrity::{self as integrity, CommitInput};

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

fn judge(message: &str, changed: &[&str]) -> integrity::Judgement {
    integrity::judge_commit(&CommitInput {
        message: message.to_owned(),
        files: Vec::new(),
        source_changed: true,
        pins: Vec::new(),
        changed_paths: strings(changed),
    })
}

fn read(file: &str) -> String {
    std::fs::read_to_string(checks_common::repository().join(file)).unwrap()
}

#[test]
fn governs_the_checker_itself_the_hooks_the_installer_the_workflows_the_contracts_and_their_checker()
 {
    let governed = integrity::governed_changes(&strings(&[
        "scripts/ci/check-test-integrity.mjs",
        "scripts/git-hooks/pre-push",
        "scripts/install-git-hooks.mjs",
        ".github/workflows/ci.yml",
        "docs/contracts/file-size.md",
        "src/contracts.test.ts",
    ]));
    assert_eq!(governed.len(), 6);
}

#[test]
fn governs_the_repo_map_doctor_which_decides_what_the_map_may_claim() {
    assert_eq!(
        integrity::governed_changes(&strings(&["scripts/repo-map-doctor.mjs"])),
        ["scripts/repo-map-doctor.mjs"]
    );
}

#[test]
fn does_not_govern_records_the_contracts_index_team_memory_the_repo_maps_cards_ordinary_source() {
    assert!(
        integrity::governed_changes(&strings(&[
            "docs/contracts/README.md",
            "docs/memory/INDEX.md",
            "docs/architecture/repo_map.yaml",
            "src/campaign/campaign-manager.ts",
        ]))
        .is_empty()
    );
}

#[test]
fn names_the_governed_files_a_commit_changed_and_accepts_only_a_sentence_of_reason() {
    let silent = judge("ci: tweak\n", &[".github/workflows/ci.yml", "src/x.ts"]);
    assert_eq!(silent.governed, [".github/workflows/ci.yml"]);
    assert_eq!(silent.governance_reason, None);
    let short = judge(
        "ci: tweak\n\nGovernance-Change: ok\n",
        &[".github/workflows/ci.yml"],
    );
    assert_eq!(short.governance_reason, None);
    let said = judge(
        "ci: tweak\n\nGovernance-Change: the audit step now allows dated, path-bound exceptions instead of failing on all of them.\n",
        &[".github/workflows/ci.yml"],
    );
    assert!(
        said.governance_reason
            .unwrap()
            .starts_with("Governance-Change: the audit step")
    );
}

#[test]
fn reads_governance_change_only_in_the_trailer_block_not_on_a_body_line() {
    let wrapped = "ci: tweak\n\nThe step changed and the text wrapped so that\nGovernance-Change: the audit step now allows dated exceptions.\nAnd the body goes on.\n\nRefs: #1\n";
    assert_eq!(
        judge(wrapped, &[".github/workflows/ci.yml"]).governance_reason,
        None
    );
    let trailer = "ci: tweak\n\nBody.\n\nRefs: #1\nGovernance-Change: the audit step now allows dated exceptions.\n";
    assert!(
        judge(trailer, &[".github/workflows/ci.yml"])
            .governance_reason
            .unwrap()
            .starts_with("Governance-Change: the audit")
    );
}

#[test]
fn ci_judges_a_push_with_the_checker_from_its_base_commit_not_from_the_push() {
    let ci = read(".github/workflows/ci.yml");
    assert!(ci.contains("git show \"$BASE_SHA:$GUARD\""));
    assert!(ci.contains("node \"$GUARD\" --base \"$BASE_SHA\""));
}

#[test]
fn the_pre_push_hook_runs_the_remotes_copy_of_the_checker_too() {
    assert!(read("scripts/git-hooks/pre-push").contains("git show \"$base:$guard\""));
    // The Rust hook builds the checker from the base commit's rust/.
    let rust = read("rust/xtask/git-hooks/pre-push");
    assert!(
        rust.contains("git archive") && rust.contains("$base"),
        "{rust}"
    );
}

#[test]
fn a_planted_governed_change_with_no_reason_is_named() {
    let silent = judge("chore: x\n", &["docs/contracts/governance.md"]);
    assert_eq!(silent.governed, ["docs/contracts/governance.md"]);
    assert_eq!(silent.governance_reason, None);
}
