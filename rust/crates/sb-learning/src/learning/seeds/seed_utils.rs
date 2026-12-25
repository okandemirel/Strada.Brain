//! `learning/seeds/seed-utils.ts`: seeding instincts, and the core seeds' copy of the same
//! function (`seedStradaConventions`), which also rewrites the text of a seed already stored.

use sb_contracts::learning::types::{
    Instinct, InstinctId, InstinctStats, InstinctStatus, InstinctType, ScopeType, TrustLevel,
};
use sb_js::JsString;

use crate::host::{date_now, random_hex};
use crate::learning::storage::learning_storage::{LearningStorage, LearningStorageError};

/// A seed convention before it is stored.
#[derive(Clone, Debug, PartialEq)]
pub struct SeedInstinct {
    pub pattern: &'static str,
    /// `action.description`.
    pub description: &'static str,
    pub scope: ScopeType,
    pub confidence: f64,
    pub trust_level: TrustLevel,
}

/// A foundational convention: global, trusted to warn.
pub(crate) const fn convention(
    pattern: &'static str,
    description: &'static str,
    confidence: f64,
) -> SeedInstinct {
    SeedInstinct {
        pattern,
        description,
        scope: ScopeType::Global,
        confidence,
        trust_level: TrustLevel::WarnEnabled,
    }
}

/// Seeds `seeds` into storage, skipping a pattern that is already present at global scope. The
/// original is `async` and awaits nothing: the work is done at the call.
pub fn seed_instincts(
    storage: &LearningStorage,
    seeds: &[SeedInstinct],
    tag: &str,
) -> Result<(), LearningStorageError> {
    seed(storage, seeds, tag, false)
}

/// `refresh`: a stored seed row whose text differs takes the seed's text. A learned instinct on
/// the same pattern is left alone.
pub(crate) fn seed(
    storage: &LearningStorage,
    seeds: &[SeedInstinct],
    tag: &str,
    refresh: bool,
) -> Result<(), LearningStorageError> {
    for item in seeds {
        let existing = storage.get_instinct_by_pattern(&item.pattern.into(), Some("global"))?;
        if let Some(mut existing) = existing {
            // Repairs rows an older build registered under project_path "".
            storage.add_instinct_scope_v2(existing.id.as_str(), "*", Some("global"), None)?;
            let description = JsString::from(item.description);
            if refresh && existing.seed == Some(true) && existing.action != description {
                existing.action = description;
                storage.update_instinct(&existing)?;
            }
            continue;
        }

        let id = format!("seed_{}_{}", date_now(), random_hex::<4>());
        let now = date_now();
        storage.create_instinct(
            &Instinct {
                id: InstinctId::from(id.clone()),
                name: item.pattern.replace('_', " ").into(),
                r#type: InstinctType::Seed,
                status: InstinctStatus::Active,
                confidence: item.confidence,
                trigger_pattern: item.pattern.into(),
                action: item.description.into(),
                context_conditions: Vec::new(),
                stats: InstinctStats::default(),
                created_at: now,
                updated_at: now,
                evolved_to: None,
                source_trajectory_ids: Vec::new(),
                tags: vec!["seed".into(), tag.into()],
                embedding: None,
                bayesian_alpha: None,
                bayesian_beta: None,
                cooling_started_at: None,
                cooling_failures: None,
                origin_session_id: None,
                origin_boot_count: None,
                cross_session_hit_count: None,
                migrated_at: None,
                factor_recency: None,
                factor_consistency: None,
                factor_scope_breadth: None,
                factor_user_validation: None,
                factor_cross_session: None,
                trust_level: Some(item.trust_level.clone()),
                seed: Some(true),
                scope_type: Some(item.scope.clone()),
                user_id: None,
            },
            None,
        )?;

        // The universal path '*' is what the default "project+universal" filter finds.
        storage.add_instinct_scope_v2(&id, "*", Some("global"), None)?;
    }
    Ok(())
}
