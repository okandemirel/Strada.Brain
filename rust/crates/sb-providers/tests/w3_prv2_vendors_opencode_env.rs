//! `opencode.test.ts`, the environment override that is read once per process: this binary holds
//! one test, so its provider is the first one the process builds.
#![allow(clippy::unwrap_used)]

mod common;

use common::wire::*;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::opencode;

fn env(window: Option<&str>) -> Env {
    window
        .map(|w| ("OPENCODE_CONTEXT_WINDOW".to_owned(), w.to_owned()))
        .into_iter()
        .collect()
}

#[test]
fn opencode_context_window_override_and_floor() {
    run(|| async {
        assert_eq!(opencode::context_window_from(&env(Some("64000"))), 64_000.0);
        let server = Server::new(Vec::new());
        let mut deps = server.deps();
        deps.env = env(Some("64000")).into();
        let provider = opencode::new(
            "k",
            "qwen3.6-plus",
            &server.origin(),
            "OpenCode (Zen/Go)",
            deps,
        )
        .unwrap();
        assert_eq!(provider.capabilities().context_window, Some(64_000.0));
        assert_eq!(opencode::context_window_from(&env(Some("100"))), 128_000.0);
        assert_eq!(opencode::context_window_from(&env(None)), 128_000.0);
    });
}
