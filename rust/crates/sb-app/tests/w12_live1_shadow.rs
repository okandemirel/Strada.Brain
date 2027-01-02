//! W12-LIVE1: both daemons index and search, take voice messages and use a learning store the
//! original made. The original runs `src/index.ts`, the port this test binary, which then is the
//! daemon. Needs `node` and the repository's `node_modules`.
//!
//! By default the port is held against the recorded original and a local sink answers the
//! provider, embeddings included (`rust/fixtures/sb-speech/W12-LIVE1`). With
//! `SB_LIVE1_OLLAMA=<host:port>` the sink hands embeddings to that Ollama and both sides run,
//! one beside the other. Real speech takes `SB_LIVE1_AUDIO` (a folder of spoken audio files) and
//! `SB_LIVE1_STT_CACHE` (a folder that holds the model) as well.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

#[cfg(unix)]
#[allow(dead_code)]
#[path = "w10_cmp1/expected.rs"]
mod expected;
#[cfg(unix)]
#[path = "w10_cmp1/normal.rs"]
mod normal;
#[cfg(unix)]
#[path = "w10_cmp1/rules.rs"]
mod rules;
#[cfg(unix)]
#[path = "w12_live1/run.rs"]
mod run;
#[cfg(unix)]
#[allow(dead_code)]
#[path = "w10_cmp1/script.rs"]
mod script;
#[cfg(unix)]
#[path = "w12_live1/scripts.rs"]
mod scripts;
#[cfg(unix)]
#[path = "w12_live1/sink.rs"]
mod sink;
#[cfg(unix)]
#[allow(dead_code)]
#[path = "w10_cmp1/world.rs"]
mod world;

#[cfg(unix)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if std::env::var_os(world::DAEMON).is_some() {
        // The install the original is told of by `STRADA_INSTALL_ROOT`.
        let install = std::env::var("STRADA_INSTALL_ROOT").expect("an install root");
        let code = sb_app::index::run(&install, &args, Default::default());
        std::process::exit(i32::from(code));
    }
    rules::hide_no_difference();
    // A name on the command line runs that script alone.
    let wanted = |name: &str| {
        let mut names = args.iter().filter(|a| !a.starts_with('-')).peekable();
        names.peek().is_none() || names.any(|a| a == name)
    };
    // Every script runs, so that one report tells of all of them.
    let failed: Vec<&str> = scripts::ALL
        .iter()
        .filter(|(name, script)| wanted(name) && std::panic::catch_unwind(|| script(name)).is_err())
        .map(|(name, _)| *name)
        .collect();
    assert!(failed.is_empty(), "failed: {failed:?}");
}

#[cfg(not(unix))]
fn main() {
    println!(
        "w12_live1_shadow: NOT RUN on this system: the comparison it reuses (w10_cmp1/world.rs) \
         stops the daemons with Unix signals"
    );
}
