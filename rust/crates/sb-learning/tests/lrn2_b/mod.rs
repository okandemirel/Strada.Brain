//! Shared by the `lrn2_*` tests: a real storage on a temp database, a pinned clock and builders
//! of invented rows.

#[path = "../common/records.rs"]
pub mod records;

use sb_contracts::learning::types::{Instinct, InstinctStats};
use sb_js::json;
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_replay::TempDir;
use sb_sqlite::Db;

/// What the clock reads in every case.
pub const NOW: f64 = 2_000_000_000_000.0;

pub fn pin_clock() {
    sb_learning::test_hooks::set_now(Some(NOW));
    sb_records::host::test_hooks::set_now(Some(NOW));
}

pub struct Store {
    pub dir: TempDir,
    pub db: Db,
    pub path: String,
    pub storage: LearningStorage,
}

impl Store {
    pub fn open() -> Store {
        pin_clock();
        let dir = TempDir::new().unwrap();
        let db = Db::spawn().unwrap();
        let path = dir.join("learning.db");
        let storage = LearningStorage::with_strada_home(db.clone(), path.clone(), dir.join("home"));
        storage.initialize().unwrap();
        Store {
            dir,
            db,
            path,
            storage,
        }
    }

    /// Raw SQL on a second connection, past every typed accessor.
    pub fn probe(&self, sql: &str, params: Vec<json::Value>) -> Vec<json::Object> {
        self.storage.flush().unwrap();
        let handle = self.db.open(&self.path).unwrap();
        let sql = sql.to_owned();
        let rows = self
            .db
            .with(&handle, move |c| {
                if sql.starts_with("SELECT") {
                    sb_sqlite::all(c, &sql, &params)
                } else {
                    sb_sqlite::run(c, &sql, &params).map(|_| Vec::new())
                }
            })
            .unwrap();
        self.db.close(&handle).unwrap();
        rows
    }
}

/// An active `error_fix` instinct with the stats of the original's mock.
pub fn instinct(id: &str) -> Instinct {
    Instinct {
        id: records::instinct(&json::parse(&format!(r#"{{"id":"{id}"}}"#)).unwrap()).id,
        name: "Test Instinct".into(),
        r#type: "error_fix".into(),
        status: "active".into(),
        confidence: 0.85,
        trigger_pattern: format!("trigger of {id}").into(),
        action: r#"{"description":"Add null check before accessing property"}"#.into(),
        context_conditions: Vec::new(),
        stats: stats(10.0, 8.0, 2.0, 0.8),
        created_at: NOW,
        updated_at: NOW,
        evolved_to: None,
        source_trajectory_ids: Vec::new(),
        tags: Vec::new(),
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
        trust_level: None,
        seed: None,
        scope_type: None,
        user_id: None,
    }
}

pub fn stats(suggested: f64, applied: f64, failed: f64, rate: f64) -> InstinctStats {
    InstinctStats {
        times_suggested: suggested,
        times_applied: applied,
        times_failed: failed,
        success_rate: rate,
        average_execution_ms: 100.0,
        ..Default::default()
    }
}

// ─── Runtime artifacts and whose they are ────────────────────────────────────

pub mod artifacts {
    use sb_contracts::agent_core::routing::routing_types::TaskType;
    use sb_contracts::learning::types::{Instinct, RuntimeArtifact, RuntimeArtifactState};
    use sb_js::json::Value;
    use sb_learning::learning::runtime_artifact_manager::*;

    use super::{Store, stats};

    pub const PROJECT: &str = "/projects/widget-shop";

    pub fn scope() -> String {
        create_project_scope_fingerprint(Some(PROJECT))
            .unwrap()
            .to_string_lossy()
    }

    pub struct World {
        pub store: Store,
        pub manager: RuntimeArtifactManager,
    }

    pub fn run(case: impl FnOnce(&World) + 'static) {
        sb_rt::run(async move {
            let store = Store::open();
            let manager = RuntimeArtifactManager::new(store.storage.clone());
            let world = World { store, manager };
            case(&world);
            world.store.storage.close().unwrap();
        })
        .unwrap();
    }

    pub fn rule(id: &str, scope_type: Option<&'static str>, user: Option<&str>) -> Instinct {
        let mut held = super::instinct(id);
        held.name = "pooling compile rule".into();
        held.r#type = "tool_usage".into();
        held.confidence = 0.95;
        held.trigger_pattern = "pooling compile error in the build".into();
        held.action = "Read the compile output, inspect the pooling files, rerun the build".into();
        held.stats = stats(9.0, 9.0, 0.0, 1.0);
        held.scope_type = scope_type.map(Into::into);
        held.user_id = user.map(str::to_owned);
        held
    }

    pub fn clean_run(artifact_id: &str, instinct_id: &str) -> RuntimeArtifactEvaluationInput {
        RuntimeArtifactEvaluationInput {
            artifact_ids: vec![artifact_id.to_owned()],
            exposed_artifact_ids: Vec::new(),
            presented_instinct_ids: vec![instinct_id.to_owned()],
            identity_key: None,
            verdict: Verdict::Clean,
            blocker: false,
            reason: "Verifier clean with the guidance in the prompt.".into(),
            failure_fingerprint: None,
        }
    }

    impl World {
        /// Stores the instinct in the project and makes its shadow artifact.
        pub fn shadow(&self, instinct: &Instinct) -> RuntimeArtifact {
            self.store
                .storage
                .create_instinct(instinct, Some(PROJECT))
                .unwrap();
            self.manager
                .materialize_shadow_artifact(instinct, Some(PROJECT))
                .unwrap()
                .artifact
        }

        /// The same, taken through to `active`.
        pub fn promote(&self, instinct: &Instinct) -> RuntimeArtifact {
            let artifact = self.shadow(instinct);
            for _ in 0..5 {
                self.manager
                    .record_evaluation(&clean_run(&artifact.id, instinct.id.as_str()))
                    .unwrap();
            }
            let promoted = self.stored(&artifact.id).unwrap();
            assert_eq!(promoted.state, RuntimeArtifactState::Active);
            promoted
        }

        pub fn stored(&self, id: &str) -> Option<RuntimeArtifact> {
            self.store.storage.get_runtime_artifact(id).unwrap()
        }

        pub fn matches(&self, user: Option<&str>) -> RuntimeArtifactMatches {
            self.manager
                .match_for_task(&MatchForTaskParams {
                    task_description: "Fix the pooling compile error and rerun the build".into(),
                    task_type: TaskType::Debugging,
                    project_world_fingerprint: Some(scope().into()),
                    available_tool_names: Vec::new(),
                    max_matches: None,
                    user_id: user.map(str::to_owned),
                })
                .unwrap()
        }

        pub fn guidance_ids(&self, user: Option<&str>) -> Vec<String> {
            let found = self.matches(user);
            found
                .active
                .iter()
                .chain(&found.shadow)
                .map(|m| m.artifact.id.as_str().to_owned())
                .collect()
        }

        /// Nobody, identified or not, is handed this artifact.
        pub fn reaches_nobody(&self, id: &str) {
            for user in [Some("alice"), Some("bob"), None] {
                assert!(
                    !self.guidance_ids(user).contains(&id.to_owned()),
                    "{user:?}"
                );
            }
        }

        pub fn reaches_everybody(&self, id: &str) {
            for user in [Some("alice"), Some("bob"), None] {
                assert!(self.guidance_ids(user).contains(&id.to_owned()), "{user:?}");
            }
        }

        pub fn activity(&self, identity: &str) -> Vec<String> {
            self.manager
                .get_recent_artifacts_for_identity(identity, &RecentArtifactsOptions::default())
                .unwrap()
                .into_iter()
                .map(|a| a.id.as_str().to_owned())
                .collect()
        }

        /// The row as it was before the owner columns: `debugClearRuntimeArtifactOwnership`.
        pub fn clear_ownership(&self, id: &str) {
            self.store.probe(
                "UPDATE runtime_artifacts SET owner_scope = 'unknown', owner_user_id = NULL WHERE id = ?",
                vec![Value::from(id)],
            );
        }
    }
}
