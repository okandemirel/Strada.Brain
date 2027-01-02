//! Port of src/tests/unit/gates-dist-build.test.ts.

#![allow(clippy::unwrap_used)]
#![cfg(unix)]

mod common;

use std::path::Path;

use common::World;
use xtask::dist_build::{
    self, Gate, NAME, State, build, dist_build_gate, dist_freshness, tests_that_read_build,
    vitest_related,
};
use xtask::gates::{Action, DETECTORS, gates};
use xtask::support::{Ctx, Env};

/// A reader's failure message.
const READER_MESSAGE: &str = "run \\`npm run build\\` before this test";
const READER: &str = "src/reads-build.test.ts";
const T0: u64 = 1_700_000_000;

/// A project with one source file, one test that reads the build, one that does not, and an npm
/// whose build writes dist/app.js with the portal opt-out it was given, or fails as tsc does.
fn fixture(build_works: bool) -> World {
    let world = World::new();
    let script = if build_works {
        "mkdir -p dist\nprintf 'portal opt-out: %s' \"$STRADA_ALLOW_PORTAL_BUILD_FAILURE\" > dist/app.js"
    } else {
        "echo 'src/app.ts(1,14): error TS2322: invented type error' >&2\nexit 2"
    };
    common::fake(&world, "npm", script);
    world.write_at("src/app.ts", "export const app = 1;\n", T0);
    world.write_at(
        READER,
        &format!(
            "expect(fs.existsSync(entry), `${{entry}} is missing: {READER_MESSAGE}`).toBe(true);\n"
        ),
        T0,
    );
    world.write_at(
        "src/plain.test.ts",
        "it(\"reads no build\", () => {});\n",
        T0,
    );
    world
}

fn returns(
    files: &[&str],
) -> impl FnMut(&Path, &[String], &[String]) -> Result<Vec<String>, String> {
    let files: Vec<String> = files.iter().map(|f| (*f).to_owned()).collect();
    move |_, _, _| Ok(files.clone())
}

fn changed() -> Vec<String> {
    vec!["src/app.ts".to_owned()]
}

/// Runs the gate's build and gives what it printed.
fn run_build(world: &World) -> (bool, String) {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let ok = build(
        &mut Ctx {
            root: world.root.clone(),
            cwd: world.root.clone(),
            env: world.env.clone(),
            out: &mut out,
            err: &mut err,
        },
        &world.root,
        "npm",
    );
    (ok, String::from_utf8_lossy(&out).into_owned())
}

fn built(world: &World) -> String {
    std::fs::read_to_string(world.root.join("dist/app.js")).unwrap()
}

fn repository_env() -> Env {
    std::env::vars_os().collect()
}

#[test]
fn finds_the_tests_in_this_repo_that_fail_asking_for_npm_run_build_and_not_this_one() {
    let root = common::repository();
    let readers = tests_that_read_build(&root).unwrap();
    for expected in [
        "src/tests/unit/live-verify-providers.test.ts",
        "src/tests/unit/live-verify-weights.test.ts",
        "src/tests/unit/restore-script.test.ts",
    ] {
        assert!(readers.iter().any(|r| r == expected), "{readers:?}");
    }
    assert!(
        !readers
            .iter()
            .any(|r| r == "src/tests/unit/gates-dist-build.test.ts")
    );
    // Each one in fact names a path in dist/: the marker is not a stray phrase.
    for file in readers {
        let text = std::fs::read_to_string(root.join(&file)).unwrap();
        assert!(
            text.contains("\"dist\"") || text.contains("dist/"),
            "{file}"
        );
    }
}

#[test]
fn counts_the_test_with_the_message_not_its_neighbour() {
    assert_eq!(
        tests_that_read_build(&fixture(true).root).unwrap(),
        [READER]
    );
}

fn state(world: &World) -> State {
    dist_freshness(&world.root).unwrap().state
}

#[test]
fn is_missing_when_there_is_no_dist() {
    let got = dist_freshness(&fixture(true).root).unwrap();
    assert_eq!(
        (got.state, got.why.as_str()),
        (State::Missing, "dist/ is missing")
    );
}

#[test]
fn is_fresh_when_it_was_built_after_the_newest_source() {
    let world = fixture(true);
    world.write_at("dist/app.js", "built", T0 + 10);
    assert_eq!(state(&world), State::Fresh);
}

#[test]
fn is_stale_when_a_source_changed_after_the_build_and_names_that_source() {
    let world = fixture(true);
    world.write_at("dist/app.js", "built", T0 + 10);
    world.write_at("src/app.ts", "export const app = 2;\n", T0 + 20);
    let got = dist_freshness(&world.root).unwrap();
    assert_eq!(
        (got.state, got.why.as_str()),
        (State::Stale, "src/app.ts changed after dist/ was built")
    );
}

#[test]
fn is_stale_when_tsconfig_json_changed_after_the_build() {
    let world = fixture(true);
    world.write_at("dist/app.js", "built", T0 + 10);
    world.write_at("tsconfig.json", "{}\n", T0 + 20);
    assert_eq!(state(&world), State::Stale);
}

#[test]
fn dates_the_build_by_its_oldest_output_so_a_file_left_from_an_earlier_build_makes_it_stale() {
    let world = fixture(true);
    world.write_at("dist/old.js", "left from an earlier build", T0 - 10);
    world.write_at("dist/app.js", "built", T0 + 10);
    assert_eq!(state(&world), State::Stale);
}

#[test]
fn stays_fresh_when_only_a_test_file_changed_tests_are_not_built_into_dist() {
    let world = fixture(true);
    world.write_at("dist/app.js", "built", T0 + 10);
    world.write_at(
        "src/plain.test.ts",
        "it(\"still reads no build\", () => {});\n",
        T0 + 20,
    );
    assert_eq!(state(&world), State::Fresh);
}

#[test]
fn builds_when_a_selected_test_reads_dist_and_dist_is_missing_as_cis_backend_only_builds_do() {
    let world = fixture(true);
    let mut asked = Vec::new();
    let gate = dist_build_gate(&world.root, &[], &changed(), &mut |root, files, readers| {
        asked.push((root.to_path_buf(), files.to_vec(), readers.to_vec()));
        Ok(vec![READER.to_owned()])
    })
    .unwrap();
    assert_eq!(
        asked,
        [(world.root.clone(), changed(), vec![READER.to_owned()])]
    );
    assert_eq!(
        gate,
        Gate::Run(format!("dist/ is missing, and {READER} reads it"))
    );
    let (ok, log) = run_build(&world);
    assert!(ok, "{log}");
    assert_eq!(built(&world), "portal opt-out: 1");
    assert!(
        world
            .mask(&log)
            .contains("built dist/ with npm run build in <n>s (backend and web portal)"),
        "{log}"
    );
}

#[test]
fn rebuilds_a_stale_dist_and_says_which_source_made_it_stale() {
    let world = fixture(true);
    world.write_at("dist/app.js", "built", T0 + 10);
    world.write_at("src/app.ts", "export const app = 2;\n", T0 + 20);
    let gate = dist_build_gate(&world.root, &[], &changed(), &mut returns(&[READER])).unwrap();
    assert_eq!(
        gate,
        Gate::Run(format!(
            "src/app.ts changed after dist/ was built, and {READER} reads it"
        ))
    );
    assert!(run_build(&world).0);
    assert_eq!(built(&world), "portal opt-out: 1");
}

#[test]
fn skips_a_dist_that_is_up_to_date_and_says_so() {
    let world = fixture(true);
    world.write_at("dist/app.js", "built", T0 + 10);
    let gate = dist_build_gate(&world.root, &[], &changed(), &mut returns(&[READER])).unwrap();
    assert_eq!(
        gate,
        Gate::Skip(format!(
            "dist/ is up to date (built after the newest src/ change); {READER} reads it"
        ))
    );
}

#[test]
fn skips_when_no_selected_test_reads_dist_even_with_no_dist_at_all() {
    let world = fixture(true);
    let gate = dist_build_gate(&world.root, &[], &changed(), &mut returns(&[])).unwrap();
    assert_eq!(
        gate,
        Gate::Skip("no selected test reads dist/ (1 test file(s) in the repo do)".to_owned())
    );
    assert!(!world.root.join("dist").exists());
}

#[test]
fn builds_for_a_contract_detector_that_reads_dist_without_asking_vitest() {
    let world = fixture(true);
    let mut asked = false;
    let gate = dist_build_gate(&world.root, &[READER], &[], &mut |_, _, _| {
        asked = true;
        Ok(Vec::new())
    })
    .unwrap();
    assert!(!asked);
    assert!(matches!(gate, Gate::Run(_)));
}

#[test]
fn assumes_every_reader_is_selected_when_vitest_cannot_say_rather_than_skip_the_build() {
    let world = fixture(true);
    let gate = dist_build_gate(&world.root, &[], &changed(), &mut |_, _, _| {
        Err("config failed to load".to_owned())
    })
    .unwrap();
    let Gate::Run(why) = gate else {
        panic!("{gate:?}");
    };
    assert!(why.contains(
        "vitest could not say which are related, so all are assumed: config failed to load"
    ));
}

#[test]
fn turns_red_on_a_failed_build_and_shows_the_builds_own_output() {
    let world = fixture(false);
    let gate = dist_build_gate(&world.root, &[], &changed(), &mut returns(&[READER])).unwrap();
    assert!(matches!(gate, Gate::Run(_)));
    let (ok, log) = run_build(&world);
    assert!(!ok);
    assert!(log.contains("invented type error"), "{log}");
    assert!(log.contains("npm run build FAILED (exit 2)"), "{log}");
    assert!(!world.root.join("dist").exists());
}

#[test]
fn selects_the_reader_that_imports_a_changed_module_and_leaves_the_one_that_does_not() {
    let candidates = [
        "src/tests/unit/live-verify-providers.test.ts".to_owned(),
        "src/tests/unit/restore-script.test.ts".to_owned(),
    ];
    let got = vitest_related(
        &common::repository(),
        &mut repository_env(),
        &["src/agents/providers/provider-registry.ts".to_owned()],
        &candidates,
    );
    assert_eq!(got, Ok(vec![candidates[0].clone()]));
}

#[test]
fn selects_nothing_from_no_candidates_to_vitest_an_empty_filter_means_every_test_file() {
    let got = vitest_related(
        &common::repository(),
        &mut repository_env(),
        &["src/agents/providers/provider-registry.ts".to_owned()],
        &[],
    );
    assert_eq!(got, Ok(Vec::new()));
}

#[test]
fn runs_the_build_gate_before_its_vitest_gates_and_judges_it_by_what_its_run_returns() {
    let list = gates(
        "origin/main",
        &changed(),
        dist_build::Gate::Run("why".to_owned()),
        "xtask",
    );
    let at = |name: &str| list.iter().position(|g| g.name == name).unwrap();
    assert!(at(NAME) < at("contract detectors"));
    assert!(at(NAME) < at("related tests"));
    assert!(matches!(list[at(NAME)].action, Action::Build));
    assert_eq!(DETECTORS.len(), 16);
    // Judged by what the build says: the runner is red when it fails.
    let world = fixture(false);
    world.write("src/contracts.test.ts", &format!("{READER_MESSAGE}\n"));
    common::fake(&world, "npx", "exit 0");
    // The Rust checks run behind these gates: a real cargo would run them over this repository.
    common::fake(&world, "cargo", "exit 0");
    world.write("scripts/repo-map-doctor.mjs", "");
    let said = world.binary(&["gates", "--base", "HEAD"]);
    assert!(world.calls().contains("cargo test -p xtask"));
    assert_eq!(said.status, 1);
    assert!(
        said.stdout.contains("  FAIL  build dist/"),
        "{}",
        said.stdout
    );
}
