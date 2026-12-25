//! `src/learning/seeds/strada-core-seeds.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn2_a;

use lrn2_a::*;
use sb_contracts::learning::types::{
    InstinctStatus, InstinctType, ScopeFilterMode, ScopeType, TrustLevel,
};
use sb_learning::learning::seeds::strada_core_seeds::*;
use sb_learning::learning::seeds::strada_mcp_seeds::*;
use sb_learning::learning::storage::learning_storage::{LearningStorage, ScopeQuery};

const PROJECT: &str = "/Users/someone/UnityProject";

fn with_seeded<F>(test: F)
where
    F: FnOnce(LearningStorage) + 'static,
{
    with_storage(|storage| async move {
        seed_strada_conventions(&storage).unwrap();
        test(storage);
    });
}

fn count(storage: &LearningStorage) -> f64 {
    storage.get_stats().unwrap().instinct_count
}

/// The triggers a project sees under the default scope filter, sorted.
fn retrieved(storage: &LearningStorage) -> Vec<String> {
    let query = ScopeQuery::new(PROJECT, ScopeFilterMode::ProjectAndUniversal);
    let mut triggers: Vec<String> = storage
        .get_instincts_for_scope(&query)
        .unwrap()
        .iter()
        .map(|i| i.trigger_pattern.to_string_lossy())
        .collect();
    triggers.sort();
    triggers
}

fn sorted(mut list: Vec<String>) -> Vec<String> {
    list.sort();
    list
}

#[test]
fn should_define_5_seed_instincts_with_correct_structure() {
    assert_eq!(STRADA_SEEDS.len(), 5);
    for seed in STRADA_SEEDS {
        assert!(!seed.pattern.is_empty());
        assert!(!seed.description.is_empty());
        assert_eq!(seed.scope, ScopeType::Global);
        assert_eq!(seed.confidence, 0.65);
        assert_eq!(seed.trust_level, TrustLevel::WarnEnabled);
    }
    // `seed: true` is not a field of the port's definition: every stored row has it.
    with_seeded(|storage| {
        for seed in STRADA_SEEDS {
            let stored = storage
                .get_instinct_by_pattern(&seed.pattern.into(), Some("global"))
                .unwrap()
                .unwrap();
            assert_eq!(stored.seed, Some(true));
        }
    });
}

#[test]
fn should_not_create_duplicate_seeds_on_re_run() {
    with_seeded(|storage| {
        seed_strada_conventions(&storage).unwrap();
        assert_eq!(count(&storage), 5.0);
    });
}

#[test]
fn should_skip_seeding_if_pattern_already_exists_at_global_scope() {
    with_seeded(|storage| {
        let first = STRADA_SEEDS[0].pattern.into();
        let before = storage
            .get_instinct_by_pattern(&first, Some("global"))
            .unwrap()
            .unwrap();

        seed_strada_conventions(&storage).unwrap();

        assert_eq!(count(&storage), 5.0);
        let after = storage
            .get_instinct_by_pattern(&first, Some("global"))
            .unwrap()
            .unwrap();
        assert_eq!(after.id, before.id);
    });
}

#[test]
fn should_store_each_seed_with_type_seed_and_status_active() {
    with_seeded(|storage| {
        for seed in STRADA_SEEDS {
            let stored = storage
                .get_instinct_by_pattern(&seed.pattern.into(), Some("global"))
                .unwrap()
                .unwrap();
            assert_eq!(stored.r#type, InstinctType::Seed);
            assert_eq!(stored.status, InstinctStatus::Active);
            assert_eq!(stored.confidence, 0.65);
            assert_eq!(stored.trust_level, Some(TrustLevel::WarnEnabled));
            assert_eq!(stored.seed, Some(true));
        }
    });
}

#[test]
fn re_seeding_rewrites_a_seed_row_that_still_carries_an_older_text() {
    with_seeded(|storage| {
        execute(
            &storage,
            "UPDATE instincts SET action = 'Use an invented async library for async operations' \
             WHERE trigger_pattern = 'async_pattern'",
        );

        seed_strada_conventions(&storage).unwrap();

        let seed = STRADA_SEEDS
            .iter()
            .find(|s| s.pattern == "async_pattern")
            .unwrap();
        let stored = storage
            .get_instinct_by_pattern(&"async_pattern".into(), Some("global"))
            .unwrap()
            .unwrap();
        assert_eq!(stored.action, sb_js::JsString::from(seed.description));
        assert_eq!(count(&storage), 5.0);
    });
}

#[test]
fn re_seeding_leaves_a_learned_instinct_on_a_seeds_pattern_alone() {
    with_storage(|storage| async move {
        let mut learned = instinct(
            "learned_async",
            "async_pattern",
            "an operator-confirmed lesson",
            0.7,
        );
        learned.r#type = InstinctType::WorkflowPattern;
        learned.scope_type = Some(ScopeType::Global);
        storage.create_instinct(&learned, None).unwrap();
        storage
            .add_instinct_scope_v2("learned_async", "*", Some("global"), None)
            .unwrap();

        seed_strada_conventions(&storage).unwrap();

        let stored = storage.get_instinct("learned_async").unwrap().unwrap();
        assert_eq!(stored.action, "an operator-confirmed lesson");
    });
}

#[test]
fn core_seeds_are_returned_under_the_default_project_universal_scope_filter() {
    with_seeded(|storage| {
        let patterns = STRADA_SEEDS.iter().map(|s| s.pattern.to_owned()).collect();
        assert_eq!(retrieved(&storage), sorted(patterns));

        let first = storage
            .get_instinct_by_pattern(&STRADA_SEEDS[0].pattern.into(), Some("global"))
            .unwrap()
            .unwrap();
        let scopes = storage.get_instinct_scopes(first.id.as_str()).unwrap();
        assert!(
            scopes
                .iter()
                .any(|s| s.project_path == "*" && s.scope_type.as_deref() == Some("global"))
        );
    });
}

#[test]
fn seed_utils_seeds_mcp_are_returned_under_the_default_project_universal_scope_filter() {
    with_storage(|storage| async move {
        seed_mcp_conventions(&storage).unwrap();
        let patterns = STRADA_MCP_SEEDS
            .iter()
            .map(|s| s.pattern.to_owned())
            .collect();
        assert_eq!(retrieved(&storage), sorted(patterns));
    });
}

#[test]
fn re_seeding_repairs_seeds_that_an_older_build_registered_under_project_path() {
    with_seeded(|storage| {
        // The pre-fix on-disk state: only a ('' , global) scope row.
        execute(
            &storage,
            "UPDATE instinct_scopes SET project_path = '' WHERE project_path = '*'",
        );
        assert_eq!(retrieved(&storage).len(), 0);

        seed_strada_conventions(&storage).unwrap();

        assert_eq!(count(&storage), 5.0);
        assert_eq!(retrieved(&storage).len(), 5);
    });
}
