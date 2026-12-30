//! The learning store of a case, and an instinct seeded into it.

use sb_contracts::learning::types::{Instinct, InstinctStats, InstinctStatus, InstinctType};
use sb_js::JsString;
use sb_js::json::Object;
use sb_learning::learning::storage::learning_storage::LearningStorage;

use super::{Rig, now};

pub fn storage(rig: &Rig) -> LearningStorage {
    let storage = LearningStorage::new(rig.db.clone(), rig.path("learning.db"));
    storage.initialize().unwrap();
    storage
}

/// One stored active instinct, with its `(project, scope, owner)` row when a case scopes it.
pub fn seed(
    storage: &LearningStorage,
    id: &str,
    kind: InstinctType,
    trigger: &str,
    action: &str,
    scope: Option<(&str, &str, Option<&str>)>,
) {
    seed_from_boot(storage, id, kind, trigger, action, scope, None);
}

/// [`seed`], for an instinct first learned in the boot given.
pub fn seed_from_boot(
    storage: &LearningStorage,
    id: &str,
    kind: InstinctType,
    trigger: &str,
    action: &str,
    scope: Option<(&str, &str, Option<&str>)>,
    origin_boot_count: Option<f64>,
) {
    let at = now();
    let instinct = Instinct {
        id: id.to_owned(),
        name: JsString::from(id),
        r#type: kind,
        status: InstinctStatus::Active,
        confidence: 0.9,
        trigger_pattern: JsString::from(trigger),
        action: JsString::from(action),
        context_conditions: Vec::new(),
        stats: InstinctStats {
            times_suggested: 6.0,
            times_applied: 6.0,
            times_failed: 0.0,
            success_rate: 1.0,
            average_execution_ms: 0.0,
            first_applied_at: None,
            last_applied_at: None,
            read_from: Object::new(),
        },
        created_at: at,
        updated_at: at,
        evolved_to: None,
        source_trajectory_ids: Vec::new(),
        tags: Vec::new(),
        embedding: None,
        bayesian_alpha: Some(4.0),
        bayesian_beta: Some(1.0),
        cooling_started_at: None,
        cooling_failures: None,
        origin_session_id: None,
        origin_boot_count,
        cross_session_hit_count: None,
        migrated_at: None,
        factor_recency: None,
        factor_consistency: None,
        factor_scope_breadth: None,
        factor_user_validation: None,
        factor_cross_session: None,
        trust_level: None,
        seed: None,
        scope_type: None,
        user_id: None,
    };
    storage.create_instinct(&instinct, None).unwrap();
    if let Some((project, kind, user)) = scope {
        storage
            .add_instinct_scope_v2(id, project, Some(kind), user)
            .unwrap();
    }
}
