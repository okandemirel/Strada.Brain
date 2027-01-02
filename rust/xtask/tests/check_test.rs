//! Behaviour of the originals that no recorded command world shows: clock precision, a run that
//! outlives its time, a program that is not there.

#![allow(clippy::unwrap_used)]

mod common;

use std::fs::File;
use std::time::{Duration, Instant, UNIX_EPOCH};

use common::World;
use xtask::dist_build::{Gate, State, build, dist_build_gate, dist_freshness};
use xtask::fix_guarded::run_vitest;
use xtask::gates::changed_src;
use xtask::support::Ctx;

/// `mtimeMs` is `sec * 1000 + nsec / 1e6`: these two differ there, and not as fractions of seconds.
#[test]
fn a_source_changed_a_hundred_nanoseconds_after_the_build_is_stale() {
    let world = World::new();
    for (file, nanos) in [("dist/a.js", 600), ("src/a.ts", 700)] {
        world.write(file, "");
        File::options()
            .write(true)
            .open(world.path(file))
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::new(1_700_000_000, nanos))
            .unwrap();
    }
    assert_eq!(dist_freshness(&world.root).unwrap().state, State::Stale);
}

#[test]
fn a_run_past_its_time_is_ended_and_what_it_started_is_not_waited_for() {
    let world = World::new();
    // The program it starts keeps the output open for a minute.
    world.write(
        "modules/vitest/vitest.mjs",
        "import { spawn } from 'node:child_process';\n\
         spawn('sleep', ['60'], { stdio: 'inherit' });\n",
    );
    let started = Instant::now();
    let run = run_vitest(
        &world.env,
        &world.root,
        &["a.test.ts".to_owned()],
        &world.root.join("modules"),
        Duration::from_secs(2),
    );
    assert!(!run.ok);
    assert!(started.elapsed() < Duration::from_secs(50));
}

#[test]
fn a_build_without_npm_names_the_error_as_node_does() {
    let world = World::new();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let mut ctx = Ctx {
        root: world.root.clone(),
        cwd: world.root.clone(),
        env: world.env.clone(),
        out: &mut out,
        err: &mut err,
    };
    assert!(!build(&mut ctx, &world.root, "no-such-npm"));
    let said = world.mask(&String::from_utf8(out).unwrap());
    let cause = if cfg!(windows) {
        "exit 1"
    } else {
        "spawnSync no-such-npm ENOENT"
    };
    assert!(
        said.contains(&format!("npm run build FAILED ({cause}) after <n>s")),
        "{said}"
    );
}

#[test]
fn a_project_that_is_not_there_has_no_test_that_reads_the_build() {
    let world = World::new();
    let gate = dist_build_gate(&world.root.join("gone"), &[], &[], &mut |_, _, _| {
        Ok(vec![])
    })
    .unwrap();
    assert_eq!(
        gate,
        Gate::Skip("no selected test reads dist/ (0 test file(s) in the repo do)".to_owned())
    );
}

/// Unix only: the stand-in for `node` is a script, which Windows does not start by that name.
/// `os.tmpdir()` of Windows is checked in `support.rs`.
#[cfg(unix)]
#[test]
fn an_empty_tmpdir_means_the_systems_own_and_not_the_current_folder() {
    let world = World::new();
    world.commit(&[("src/a.sh", Some("1\n"))], "chore: start");
    world.commit(
        &[("src/a.sh", Some("2\n")), ("src/a.test.ts", Some(""))],
        "fix: two",
    );
    // The worktree is where the test runner is started.
    common::fake(&world, "node", "pwd >> \"$LOG\"\nexit 1");
    let said = world.binary_with(
        &["fix-guarded", "--base", "HEAD~1"],
        &[("TMPDIR", ""), ("TMP", ""), ("TEMP", "")],
    );
    assert_eq!(said.status, 1, "{}", said.stderr);
    let calls = world.calls();
    assert!(
        calls.contains("\n/tmp/fix-guarded-") || calls.contains("\n/private/tmp/fix-guarded-"),
        "{calls}"
    );
}

#[test]
fn a_check_that_reads_history_drops_git_variables() {
    let world = World::new();
    world.commit(&[("src/a.ts", Some("1"))], "feat: a");
    world.commit(&[("src/a.ts", Some("2"))], "feat: b");
    let args = ["test-integrity", "--base", "HEAD~1"];
    let plain = world.run(&args);
    let steered = world.run_in("", &args, &[("GIT_DIR", "/nowhere/at/all")]);
    assert_eq!(plain.status, 0, "{}", plain.stderr);
    assert_eq!(
        (steered.status, steered.stdout, steered.stderr),
        (plain.status, plain.stdout, plain.stderr)
    );
    let mut env = world.env.clone();
    env.insert("GIT_DIR".into(), "/nowhere/at/all".into());
    assert_eq!(changed_src(&world.root, &env, "HEAD~1"), ["src/a.ts"]);
}
