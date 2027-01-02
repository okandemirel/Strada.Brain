//! `src/tests/clean-checkout.test.ts`. Contract: docs/contracts/clean-checkout.md, rule
//! no-runtime-entry-in-checkout. The original runs a child vitest under its worker setup; here
//! `cargo xtask clean-checkout -- <program>` watches a run, and this runs it.

#![allow(clippy::unwrap_used)]

mod common;

use common::World;

fn shell() -> String {
    common::shell().to_string_lossy().into_owned()
}

fn run(world: &World, script: &str) -> common::Said {
    world.run(&["clean-checkout", "--", &shell(), "-c", script])
}

#[test]
fn fails_naming_the_path_it_wrote_under_either_root_while_the_files_that_keep_to_their_own_folder_pass()
 {
    let world = World::new();
    // Already there when the run starts, as a daemon's lock is in a live checkout.
    world.write(".strada/runtime.lock", "");
    std::fs::create_dir_all(world.root.join("work")).unwrap();
    let work = world.root.join("work");
    let sh = shell();
    let in_work =
        |script: &str| world.run_in("work", &["clean-checkout", "--", &sh, "-c", script], &[]);

    // A database opened at a relative default resolves against the working directory.
    let leaks = in_work("mkdir -p .strada-memory && : > .strada-memory/probe.db");
    assert_eq!(leaks.status, 1, "{leaks:?}");
    let want = format!(
        "left {} in the checkout it runs from",
        work.join(".strada-memory/probe.db").display()
    );
    assert!(leaks.stderr.contains(&want), "{leaks:?}");
    assert!(
        leaks.stderr.contains("docs/contracts/clean-checkout.md"),
        "{leaks:?}"
    );

    // A vault built from the install root lands beside the source.
    let root = in_work("mkdir -p ../.strada/vault && : > ../.strada/vault/index.db");
    assert_eq!(root.status, 1, "{root:?}");
    let want = format!(
        "left {} in the checkout",
        world.root.join(".strada/vault/index.db").display()
    );
    assert!(root.stderr.contains(&want), "{root:?}");

    let own = in_work("d=$(mktemp -d) && : > \"$d/probe.db\" && rm -r \"$d\"");
    assert_eq!(own.status, 0, "{own:?}");
    let tidied = in_work(": > ../.strada/probe.lock && rm ../.strada/probe.lock");
    assert_eq!(tidied.status, 0, "{tidied:?}");
}

#[test]
fn the_run_s_own_failure_is_kept() {
    let world = World::new();
    assert_eq!(run(&world, "exit 3").status, 3);
    assert_eq!(world.run(&["clean-checkout"]).status, 2);
}
