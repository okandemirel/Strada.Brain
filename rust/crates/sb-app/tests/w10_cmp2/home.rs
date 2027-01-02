//! What every scenario's daemon is given, on top of the place of the first comparison.

use sb_replay::shadow::{Bench, Input, Seed};

use super::world;

/// A program that notes what it was asked in `home/calls.log`.
fn noting(name: &str, then: &str) -> Seed {
    let script = format!("#!/bin/sh\nprintf '%s\\n' \"{name} $*\" >> \"$HOME/calls.log\"\n{then}");
    Seed::File {
        bytes: script.into_bytes(),
        mode: 0o755,
    }
}

/// `npm view` answers with the version the file `registry-version` names: the fake registry.
const NPM: &str = r#"if [ "$1" = view ]; then cat "$HOME/registry-version" 2>/dev/null; fi
exit 0
"#;

pub fn input(bench: &Bench, web: u16, more: &[(&str, &str)]) -> Input {
    let root = bench.root();
    let strada_home = format!("{root}/home/strada-home");
    let mut env = vec![
        ("TZ", "UTC"),
        ("STRADA_HOME", strada_home.as_str()),
        ("STRADA_DAEMON_INTERVAL_MS", "300000"),
        ("AUTO_UPDATE_AUTO_RESTART", "false"),
    ];
    let sink = bench.sink_origin().expect("a sink");
    env.push(("EMBEDDING_BASE_URL", sink.as_str()));
    env.extend_from_slice(more);
    let mut input = world::input(bench, web, &env);
    input
        .files
        .retain(|(name, _)| name != "home/fakes/npm" && name != "install/package.json");
    // The original reads its own sources from here, as modules.
    input.files.push((
        "install/package.json".to_owned(),
        Seed::text(r#"{"name":"strada-brain","version":"1.0.0","type":"module"}"#),
    ));
    input
        .files
        .push(("home/fakes/npm".to_owned(), noting("npm", NPM)));
    input
        .files
        .push(("home/registry-version".to_owned(), Seed::text("1.0.0\n")));
    input
}
