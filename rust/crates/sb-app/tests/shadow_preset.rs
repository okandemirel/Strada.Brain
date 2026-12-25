//! `strada preset ...` shadow run: the original entry point and the built binary, one input, the
//! same place, every effect compared (`sb_replay::shadow`). Needs `node` and the repository's
//! `node_modules`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use common::Install;
use sb_replay::shadow::{Bench, Entry, Input, Seed, Side, differences};

fn input(bench: &Bench, args: &[&str]) -> Input {
    Input {
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        env: vec![
            ("STRADA_SOURCE_CHECKOUT".to_owned(), "false".to_owned()),
            (
                "STRADA_LAUNCH_CWD".to_owned(),
                format!("{}/home", bench.root()),
            ),
        ],
        files: vec![(
            "home/.strada/.env".to_owned(),
            Seed::text("# invented\nLOG_LEVEL=debug\nSYSTEM_PRESET=free\n"),
        )],
        ..Input::default()
    }
}

fn env_file(tree: &std::collections::BTreeMap<String, Entry>) -> String {
    match tree.get("home/.strada/.env") {
        Some(Entry::File { bytes, .. }) => String::from_utf8_lossy(bytes).into_owned(),
        other => panic!("no .env: {other:?}"),
    }
}

#[test]
fn the_binary_does_what_the_original_does() {
    let install = Install::new();
    let original = Side::original("src/index.ts");
    let port = Side::new(install.program());
    let bench = Bench::new().unwrap();
    for args in [
        &["preset", "list"][..],
        &["preset", "show", "budget"],
        &["preset", "show", "nope"],
        &["preset", "set", "budget"],
        &["preset", "set"],
    ] {
        let input = input(&bench, args);
        let theirs = bench.run(&original, &input).unwrap();
        let ours = bench.run(&port, &input).unwrap();
        let found = differences(&theirs, &ours);
        assert!(found.is_empty(), "{args:?}: {found:?}");
        // Not an empty agreement.
        assert!(
            !theirs.stdout.is_empty() || !theirs.stderr.is_empty(),
            "{args:?}"
        );
        if args == ["preset", "set", "budget"] {
            assert!(env_file(&ours.tree).contains("SYSTEM_PRESET=budget\n"));
        }
    }
}

/// dotenv says it on stdout, once, and reads the `.env`.
#[test]
fn a_dotenv_key_without_a_vault_is_said_as_the_original_says_it() {
    let install = Install::new();
    let bench = Bench::new().unwrap();
    let mut input = input(&bench, &["preset", "list"]);
    input
        .env
        .push(("DOTENV_KEY".to_owned(), "invented".to_owned()));
    let theirs = bench.run(&Side::original("src/index.ts"), &input).unwrap();
    let ours = bench.run(&Side::new(install.program()), &input).unwrap();
    let found = differences(&theirs, &ours);
    assert!(found.is_empty(), "{found:?}");
    let said = String::from_utf8_lossy(&ours.stdout).into_owned();
    assert_eq!(said.matches("You set DOTENV_KEY but").count(), 1, "{said}");
}

#[test]
fn a_binary_that_writes_elsewhere_is_reported() {
    let install = Install::new();
    let bench = Bench::new().unwrap();
    let input = input(&bench, &["preset", "set", "budget"]);
    let theirs = bench.run(&Side::original("src/index.ts"), &input).unwrap();
    let port =
        Side::new(install.program()).env("STRADA_HOME", format!("{}/home/own", bench.root()));
    let ours = bench.run(&port, &input).unwrap();
    let found = differences(&theirs, &ours);
    let paths: Vec<&str> = found.iter().map(|d| d.path.as_str()).collect();
    for path in ["file home/.strada/.env", "home/own/.env"] {
        assert!(paths.contains(&path), "{found:?}");
    }
}
