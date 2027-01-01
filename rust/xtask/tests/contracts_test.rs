//! `src/contracts.test.ts`: the contracts under docs/contracts/ are rules with teeth.

#![allow(clippy::unwrap_used)]

mod checks_common;
mod common;

use common::World;
use xtask::ratchets::contracts::{self, Contract, Counts, PINNED};

fn load() -> (std::path::PathBuf, Vec<Contract>) {
    let root = checks_common::repository();
    let all = contracts::load(&root).unwrap();
    (root, all)
}

#[test]
fn every_contract_has_the_fixed_anatomy() {
    assert_eq!(contracts::anatomy(&load().1), Vec::<String>::new());
}

#[test]
fn every_rule_is_keyed_by_content_appears_on_its_dont_line_and_has_a_live_detector_that_names_it_back()
 {
    let (root, all) = load();
    assert_eq!(
        contracts::rules_and_detectors(&root, &all),
        Vec::<String>::new()
    );
    // And in the Rust tree.
    assert_eq!(contracts::rust_tree(&root, &all), Vec::<String>::new());
}

#[test]
fn every_rules_detector_is_one_the_gates_run_detectors_in_scripts_ci_gates_mjs() {
    let (root, all) = load();
    assert_eq!(
        contracts::detectors_the_gates_run(&root, &all).unwrap(),
        Vec::<String>::new()
    );
    // `cargo xtask checks` runs the Rust detector of every rule.
    for (rule, detector) in contracts::RUST_DETECTORS {
        let Some(detector) = detector else { continue };
        let (package, test) = detector.split_once("/tests/").unwrap();
        let test = test.trim_end_matches(".rs");
        let package = package.rsplit('/').next().unwrap();
        assert!(
            (package == "xtask" && xtask::support::CHECK_TESTS.contains(&test))
                || xtask::support::CRATE_CHECK_TESTS.contains(&(package, test)),
            "{rule}: {detector}"
        );
    }
    // The gates' port runs the same list.
    for c in &all {
        let text = std::fs::read_to_string(root.join("docs/contracts").join(&c.file)).unwrap();
        for found in text.split("\"file\": \"").skip(1) {
            let file = found.split('"').next().unwrap();
            if file.ends_with(".test.ts") {
                assert!(xtask::gates::DETECTORS.contains(&file), "{file}");
            }
        }
    }
}

#[test]
fn every_declared_single_producer_exists_and_exports_what_it_promises() {
    let (root, all) = load();
    assert_eq!(contracts::producers(&root, &all), Vec::<String>::new());
}

#[test]
fn the_index_lists_every_contract_and_nothing_else() {
    let (root, all) = load();
    let (linked, files) = contracts::index(&root, &all).unwrap();
    assert_eq!(linked, files);
}

#[test]
fn the_agents_md_router_points_at_the_index_and_only_at_contracts_that_exist() {
    assert_eq!(
        contracts::router(&checks_common::repository()).unwrap(),
        Vec::<String>::new()
    );
}

#[test]
fn the_number_of_rules_that_gate_is_pinned() {
    assert_eq!(
        PINNED,
        Counts {
            contracts: 12,
            active: 12,
            rules: 13,
            error_rules: 13
        }
    );
    assert_eq!(contracts::counts(&load().1), PINNED);
}

const PLANTED: &str = "---\nid: other\nstatus: retired\nscope: short\nrules:\n  [{\"id\": \"dn-1\", \"severity\": \"info\", \"detector\": {\"kind\": \"vitest\", \"file\": \"src/gone.test.ts\"}}]\nsingle_producer: {\"file\": \"src/p.ts\", \"exports\": [\"gone\"]}\nrelated: [\"nobody\"]\n---\n# planted\n";

#[test]
fn a_path_of_a_contract_is_joined_below_the_repository() {
    let world = World::new();
    world.write(
        "docs/contracts/planted.md",
        "---\nid: planted\nrules: [{\"id\": \"planted-rule\", \"severity\": \"error\", \"text\": \"t\", \"detector\": {\"kind\": \"vitest\", \"file\": \"gone/../src/a.test.ts\"}}]\n\
         single_producer: {\"file\": \"/src/p.ts\", \"exports\": [\"kept\"]}\n---\n\n## Don't\n{#planted-rule}\n",
    );
    world.write("src/a.test.ts", "// docs/contracts/planted.md\n");
    world.write("src/p.ts", "export const kept = 1;\n");
    let all = contracts::load(&world.root).unwrap();
    assert_eq!(
        contracts::rules_and_detectors(&world.root, &all),
        Vec::<String>::new()
    );
    assert_eq!(
        contracts::producers(&world.root, &all),
        Vec::<String>::new()
    );
}

#[test]
fn a_planted_broken_contract_is_named_by_every_check() {
    let world = World::new();
    world.write("docs/contracts/planted.md", PLANTED);
    world.write("docs/contracts/README.md", "- [x](other.md)\n");
    world.write("src/p.ts", "export const kept = 1;\n");
    world.write(
        "scripts/ci/gates.mjs",
        "export const DETECTORS = [\n  \"src/a.test.ts\",\n];\n",
    );
    world.write("AGENTS.md", "docs/contracts/absent.md\n");
    let all = contracts::load(&world.root).unwrap();
    let anatomy = contracts::anatomy(&all);
    for want in [
        "planted.md: id must equal the file name",
        "planted.md: status is active or draft",
        "planted.md: scope must say something",
        "planted.md: read_trigger must say something",
        "planted.md: keywords missing",
        "planted.md: missing section \"## Don't\"",
        "planted.md: related contract \"nobody\" does not exist",
    ] {
        assert!(anatomy.iter().any(|p| p == want), "{want}: {anatomy:?}");
    }
    assert_eq!(
        contracts::rules_and_detectors(&world.root, &all),
        [
            "planted.md#dn-1: id must be a content key, not a position",
            "planted.md#dn-1: severity is error or warn",
            "planted.md#dn-1: rule text missing",
            "planted.md#dn-1: no \"{#dn-1}\" on a Don't line",
            "planted.md#dn-1: detector src/gone.test.ts does not exist",
        ]
    );
    assert_eq!(
        contracts::detectors_the_gates_run(&world.root, &all).unwrap(),
        ["planted.md#dn-1: src/gone.test.ts is not in DETECTORS"]
    );
    assert_eq!(
        contracts::producers(&world.root, &all),
        ["planted.md: src/p.ts does not export gone"]
    );
    assert_eq!(
        contracts::router(&world.root).unwrap(),
        [
            "AGENTS.md does not name docs/contracts/README.md",
            "absent.md"
        ]
    );
    assert_eq!(
        contracts::counts(&all),
        Counts {
            contracts: 1,
            active: 0,
            rules: 1,
            error_rules: 0
        }
    );
    let rust = contracts::rust_tree(&world.root, &all);
    assert!(
        rust.iter()
            .any(|p| p == "planted.md#dn-1: no Rust detector listed"),
        "{rust:?}"
    );
    assert!(
        rust.iter()
            .any(|p| p == "planted.md: no Rust producer listed"),
        "{rust:?}"
    );
}
