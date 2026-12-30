//! `orchestrator-recovery-learning-wiring.test.ts`: the engine a run uses is the engine that learns.

#![allow(clippy::unwrap_used)]

mod ag2_turns_support;

use std::cell::RefCell;
use std::rc::Rc;

use ag2_turns_support::*;
use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_contracts::learning::types::DEFAULT_LEARNING_CONFIG;
use sb_contracts::learning::types::{Instinct, InstinctStats};
use sb_contracts::traits::ErrorLessons;
use sb_js::JsString;
use sb_js::json::Value;
use sb_learning::learning::hooks::error_learning_hooks::ErrorLearningHooks;
use sb_learning::learning::matching::pattern_matcher::{PatternMatcher, PatternMatcherOptions};
use sb_learning::learning::pipeline::learning_pipeline::LearningPipeline;
use sb_learning::learning::scoring::confidence_scorer::{ConfidenceScorer, ConfidenceScorerConfig};
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_replay::TempDir;
use sb_turn::agents::orchestrator_autonomy_tracker::{
    AutonomyBundle, CreateAutonomyBundleParams, ErrorLearning, create_autonomy_bundle,
};
use sb_verify::agents::autonomy::error_recovery::ResolutionReport;

const CS0006: &str =
    "Assets/App.cs(1,1): CS0006 — Metadata file 'Strada.Modules.dll' could not be found";
const RULE: &str = "cs0006-build-dependency";

struct World {
    db: sb_sqlite::Db,
    dir: TempDir,
    storage: LearningStorage,
    hooks: Rc<ErrorLearningHooks>,
}

fn taught_rule(storage: &LearningStorage) {
    let now = sb_rt::date_now();
    let rule = Instinct {
        id: RULE.to_owned(),
        name: js(RULE),
        r#type: "error_fix".into(),
        status: "active".into(),
        confidence: 0.8,
        trigger_pattern: js(CS0006),
        action: js("Build the dependency project first, then re-run"),
        context_conditions: Vec::new(),
        stats: InstinctStats {
            times_suggested: 6.0,
            times_applied: 6.0,
            times_failed: 0.0,
            success_rate: 1.0,
            ..InstinctStats::default()
        },
        created_at: now,
        updated_at: now,
        bayesian_alpha: Some(4.0),
        bayesian_beta: Some(1.0),
        evolved_to: None,
        source_trajectory_ids: Vec::new(),
        tags: Vec::new(),
        embedding: None,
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
    };
    storage.create_instinct(&rule, None).unwrap();
}

fn world() -> World {
    let dir = TempDir::new().unwrap();
    let db = sb_sqlite::Db::spawn().unwrap();
    let storage = LearningStorage::new(db.clone(), format!("{}/learning.db", dir.path()));
    storage.initialize().unwrap();
    let pipeline = LearningPipeline::new(
        storage.clone(),
        DEFAULT_LEARNING_CONFIG.clone(),
        None,
        None,
        None,
    )
    .unwrap();
    let hooks = Rc::new(ErrorLearningHooks::new(
        pipeline,
        PatternMatcher::new(storage.clone(), PatternMatcherOptions::default()),
        ConfidenceScorer::new(ConfidenceScorerConfig::default()),
        storage.clone(),
    ));
    taught_rule(&storage);
    World {
        db,
        dir,
        storage,
        hooks,
    }
}

impl World {
    /// The exposure log, oldest first: the named columns of each row.
    fn log<const N: usize>(&self, columns: [&'static str; N]) -> Vec<[Value; N]> {
        let handle = self
            .db
            .open_existing(&format!("{}/learning.db", self.dir.path()), true)
            .unwrap();
        self.db
            .with(&handle, |c| {
                sb_sqlite::all(c, "SELECT * FROM instinct_exposure_log ORDER BY id", &[])
            })
            .unwrap()
            .iter()
            .map(|row| columns.map(|key| row.get(key).cloned().unwrap_or(Value::Null)))
            .collect()
    }

    /// `[instinct_id, session_id, task_run_id]` of each exposure.
    fn exposures(&self) -> Vec<[String; 3]> {
        self.log(["instinct_id", "session_id", "task_run_id"])
            .into_iter()
            .map(|row| {
                row.map(|v| {
                    v.as_str()
                        .map(JsString::to_string_lossy)
                        .unwrap_or_default()
                })
            })
            .collect()
    }

    fn bundle(&self, run_id: &Rc<RefCell<Option<String>>>) -> AutonomyBundle {
        let asked = run_id.clone();
        let hooks: Rc<dyn ErrorLessons> = self.hooks.clone();
        create_autonomy_bundle(CreateAutonomyBundleParams {
            prompt: js("fix the build"),
            iteration_budget: 5.0,
            error_learning: Some(ErrorLearning {
                hooks,
                session_id: Some("chat-42".to_owned()),
                resolve_task_run_id: Some(Rc::new(move || asked.borrow().clone())),
                user_id: None,
            }),
            ..CreateAutonomyBundleParams::default()
        })
        .unwrap()
    }
}

fn failing_result() -> ToolResult {
    ToolResult {
        tool_call_id: Value::Null,
        content: js(CS0006),
        is_error: Some(true),
        metadata: None,
    }
}

fn exposure(run_id: &str) -> [String; 3] {
    [RULE, "chat-42", run_id].map(str::to_owned)
}

#[test]
fn records_the_exposure_under_the_runs_own_scope_asked_for_at_analysis_time() {
    run(async {
        let w = world();
        let live: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(Some("run-1".to_owned())));
        let bundle = w.bundle(&live);
        assert!(bundle.error_recovery.is_learning_enabled());

        let analysis = bundle
            .error_recovery
            .analyze("dotnet_build", &failing_result())
            .unwrap()
            .unwrap();
        assert!(analysis.has_errors);
        assert!(
            analysis
                .recovery_injection
                .to_string_lossy()
                .contains("Build the dependency project first")
        );
        assert_eq!(w.exposures(), [exposure("run-1")]);

        *live.borrow_mut() = Some("run-2".to_owned());
        bundle
            .error_recovery
            .analyze("dotnet_build", &failing_result())
            .unwrap();
        assert_eq!(w.exposures(), [exposure("run-1"), exposure("run-2")]);
        bundle.error_recovery.flush_learning().await;
        w.storage.close().unwrap();
    });
}

#[test]
fn a_host_with_no_hooks_keeps_an_engine_that_analyses_and_does_not_learn() {
    run(async {
        let w = world();
        let bundle = create_autonomy_bundle(CreateAutonomyBundleParams {
            prompt: js("fix the build"),
            iteration_budget: 5.0,
            ..CreateAutonomyBundleParams::default()
        })
        .unwrap();
        assert!(!bundle.error_recovery.is_learning_enabled());
        let analysis = bundle
            .error_recovery
            .analyze("dotnet_build", &failing_result())
            .unwrap()
            .unwrap();
        assert!(analysis.has_errors);
        assert!(w.exposures().is_empty());
        w.storage.close().unwrap();
    });
}

#[test]
fn with_no_run_named_the_exposure_and_its_judgement_still_share_one_scope() {
    run(async {
        let w = world();
        let bundle = w.bundle(&Rc::default());
        let analysis = bundle
            .error_recovery
            .analyze("dotnet_build", &failing_result())
            .unwrap()
            .unwrap();
        let shown = w.exposures()[0].clone();
        assert_eq!(shown[..2], [RULE, "chat-42"].map(str::to_owned));
        assert!(!shown[2].is_empty());

        bundle
            .error_recovery
            .record_resolution(ResolutionReport {
                tool_name: "dotnet_build".to_owned(),
                error_output: js(CS0006),
                analysis,
                action: js("Built the dependency project first, then re-ran"),
                success: true,
                resolution_time_ms: None,
                attempts: None,
                applied_instinct_ids: Some(vec![RULE.to_owned()]),
                task_run_id: None,
                correlation_id: None,
                derivation: None,
            })
            .await
            .unwrap();
        bundle.error_recovery.flush_learning().await;
        let judged = w.log(["task_run_id", "judged_at", "judged_as"]);
        assert_eq!(judged.len(), 1);
        assert_eq!(judged[0][0], Value::from(shown[2].as_str()));
        assert_ne!(judged[0][1], Value::Null);
        w.storage.close().unwrap();
    });
}

/// The wiring nothing drives, read as text.
mod production_wiring {
    #[test]
    fn the_engine_setup_passes_them_into_the_bundle_it_is_about_to_run() {
        let setup = include_str!("../../sb-engine/src/agent_core/engine/setup/run_context.rs");
        assert!(setup.contains("let error_learning_hooks = deps.error_learning_hooks();"));
        let (_, learning) = setup
            .split_once("let error_learning = error_learning_hooks.map(|hooks| {")
            .unwrap();
        let (learning, after) = learning.split_once("\n    });").unwrap();
        assert!(learning.contains("session_id: Some(chat_id.clone()),"));
        assert!(learning.contains(
            "resolve_task_run_id: Some(Rc::new(move || {\n                \
             deps.get_task_execution_context()\n                    \
             .and_then(|c| c.task_run_id)"
        ));
        let (_, bundle) = after.split_once("CreateAutonomyBundleParams {").unwrap();
        let (bundle, _) = bundle.split_once("})").unwrap();
        assert!(bundle.contains("error_learning,"));
    }

    #[test]
    fn the_orchestrator_exposes_the_hooks_to_the_engine() {
        let shell = include_str!("../src/agents/orchestrator/engine_shell.rs");
        assert!(shell.contains(
            "fn error_learning_hooks(&self) -> Option<Rc<dyn ErrorLessons>> {\n        \
             self.0.error_learning_hooks.clone()"
        ));
    }
}
