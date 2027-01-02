//! `opencode.ts` reads its two limits as the module is imported, which `index.ts` does before the
//! setup wizard runs: a later reload of the `.env` does not change them. They are read once in a
//! process, so this binary holds one test.
#![allow(clippy::unwrap_used)]

mod common;

use common::wire::*;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_log::runtime_paths;
use sb_providers::agents::providers::opencode;

#[test]
fn the_limits_are_those_of_the_first_load() {
    run(|| async {
        let mut env = runtime_paths::process_env();
        env.insert("OPENCODE_CONTEXT_WINDOW".to_owned(), "64000".to_owned());
        env.insert("OPENCODE_MAX_TOKENS".to_owned(), "9000".to_owned());
        runtime_paths::lay_env(&env, &[]);
        env.insert("OPENCODE_CONTEXT_WINDOW".to_owned(), "32000".to_owned());
        env.insert("OPENCODE_MAX_TOKENS".to_owned(), "5000".to_owned());
        runtime_paths::lay_env(&env, &[]);
        let server = Server::new(Vec::new());
        let mut deps = server.deps();
        deps.env = env.into();
        let url = server.origin();
        let provider = opencode::new("k", "qwen3.6-plus", &url, "OpenCode (Zen/Go)", deps).unwrap();
        let limits = provider.capabilities();
        assert_eq!(limits.context_window, Some(64_000.0));
        assert_eq!(limits.max_tokens, 9_000.0);
    });
}
