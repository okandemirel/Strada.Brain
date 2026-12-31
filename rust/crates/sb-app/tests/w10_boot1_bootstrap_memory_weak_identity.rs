//! `src/core/bootstrap-memory.test.ts`, "logs the weak identity once". The flag is per process
//! and the original's `_resetWeakIdentityLog` is not ported, so this binary holds this case only.

#![allow(clippy::unwrap_used)]

mod w10_boot1b_support;

use sb_app::core::bootstrap_memory::{EmbeddingIdentitySource, embedding_provider_identity};
use sb_log::logger::Level;
use w10_boot1b_support::{lines, logger};

struct Source(&'static str, Option<&'static str>);

impl EmbeddingIdentitySource for Source {
    fn identity_name(&self) -> Option<String> {
        Some(self.0.to_owned())
    }
    fn identity_dimensions(&self) -> f64 {
        8.0
    }
    fn model_id(&self) -> Option<String> {
        self.1.map(str::to_owned)
    }
}

#[test]
fn embedding_provider_identity_uses_the_model_id_codex_round_7_20_falls_back_to_name_dimensions_only_when_nothing_else_is_available_and_logs_the_weak_identity_once()
 {
    let log = logger();
    // A strong identity never logs, and does not use the once up.
    let quiet = logger();
    embedding_provider_identity(&Source("custom", Some("m")), Some(quiet));
    assert!(lines(quiet, Level::Warn).is_empty());

    assert_eq!(
        embedding_provider_identity(&Source("custom", None), Some(log)),
        "custom:8d"
    );
    assert_eq!(
        embedding_provider_identity(&Source("other", None), Some(log)),
        "other:8d"
    );
    let warned = lines(log, Level::Warn);
    assert_eq!(warned.len(), 1);
    assert!(warned[0].contains("exposes no model id"), "{warned:?}");
}
