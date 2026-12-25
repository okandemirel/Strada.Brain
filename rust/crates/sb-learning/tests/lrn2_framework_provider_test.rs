//! `src/intelligence/framework/framework-provider.test.ts`: the cases on the framework seeds.
//! The schema provider's and prompt generator's are `sb-codeintel`'s.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn2_a;

use lrn2_a::with_storage;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::learning::types::{ScopeType, TrustLevel};
use sb_learning::learning::seeds::framework_seeds::seed_all_framework_conventions;
use sb_learning::learning::seeds::seed_utils::SeedInstinct;
use sb_learning::learning::seeds::strada_mcp_seeds::{STRADA_MCP_SEEDS, seed_mcp_conventions};
use sb_learning::learning::seeds::strada_modules_seeds::{
    STRADA_MODULES_SEEDS, seed_modules_conventions,
};
use sb_learning::learning::storage::learning_storage::{LearningStorage, LearningStorageError};

fn all_confidence_060(seeds: &[SeedInstinct]) {
    for seed in seeds {
        assert_eq!(seed.confidence, 0.60);
    }
}

/// The definitions, and `seed: true` on the rows they are stored as.
fn correct_structure(
    seeds: &'static [SeedInstinct],
    store: fn(&LearningStorage) -> Result<(), LearningStorageError>,
) {
    for seed in seeds {
        assert!(!seed.pattern.is_empty());
        assert!(!seed.description.is_empty());
        assert_eq!(seed.scope, ScopeType::Global);
        assert_eq!(seed.trust_level, TrustLevel::WarnEnabled);
    }
    with_storage(move |storage| async move {
        store(&storage).unwrap();
        for seed in seeds {
            let stored = storage
                .get_instinct_by_pattern(&seed.pattern.into(), Some("global"))
                .unwrap()
                .unwrap();
            assert_eq!(stored.seed, Some(true));
        }
    });
}

fn contains(seeds: &[SeedInstinct], patterns: [&str; 3]) {
    for pattern in patterns {
        assert!(seeds.iter().any(|s| s.pattern == pattern), "{pattern}");
    }
}

mod strada_modules_seeds {
    use super::*;

    #[test]
    fn strada_modules_seeds_has_3_entries() {
        assert_eq!(STRADA_MODULES_SEEDS.len(), 3);
    }

    #[test]
    fn all_seeds_have_confidence_0_60() {
        all_confidence_060(STRADA_MODULES_SEEDS);
    }

    #[test]
    fn all_seeds_have_correct_structure() {
        correct_structure(STRADA_MODULES_SEEDS, seed_modules_conventions);
    }

    #[test]
    fn contains_expected_patterns() {
        contains(
            STRADA_MODULES_SEEDS,
            [
                "strada_modules_registration",
                "strada_modules_dependency_order",
                "strada_modules_isolation",
            ],
        );
    }
}

mod strada_mcp_seeds {
    use super::*;

    #[test]
    fn strada_mcp_seeds_has_3_entries() {
        assert_eq!(STRADA_MCP_SEEDS.len(), 3);
    }

    #[test]
    fn all_seeds_have_confidence_0_60() {
        all_confidence_060(STRADA_MCP_SEEDS);
    }

    #[test]
    fn all_seeds_have_correct_structure() {
        correct_structure(STRADA_MCP_SEEDS, seed_mcp_conventions);
    }

    #[test]
    fn contains_expected_patterns() {
        contains(
            STRADA_MCP_SEEDS,
            [
                "strada_mcp_tool_usage",
                "strada_mcp_bridge_awareness",
                "strada_mcp_resource_authority",
            ],
        );
    }
}

fn installed(modules: bool, mcp: bool) -> StradaDepsStatus {
    StradaDepsStatus {
        core_installed: true,
        modules_installed: modules,
        mcp_installed: mcp,
        ..StradaDepsStatus::default()
    }
}

/// How many instincts seeding with `deps` leaves.
fn seeds(deps: Option<StradaDepsStatus>, expected: usize) {
    with_storage(move |storage| async move {
        seed_all_framework_conventions(storage.clone(), deps)
            .await
            .unwrap();
        assert_eq!(storage.get_stats().unwrap().instinct_count, expected as f64);
    });
}

mod framework_seeds {
    use super::*;

    // `typeof` says nothing here: the function is called.
    #[test]
    fn seed_all_framework_conventions_is_a_function() {
        seeds(None, 5);
    }

    // The arity: storage, and dependencies that may be left out.
    #[test]
    fn seed_all_framework_conventions_accepts_storage_and_optional_deps() {
        seeds(None, 5);
        seeds(Some(installed(false, false)), 5);
        seeds(Some(installed(true, false)), 8);
        seeds(Some(installed(true, true)), 11);
    }
}
