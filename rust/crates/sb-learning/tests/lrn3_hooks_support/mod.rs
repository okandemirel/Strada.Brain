//! What the `lrn3_*` pipeline and hooks tests share: a storage on a new database inside `sb_rt`,
//! and builders of invented rows, events and contexts.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../common/records.rs"]
pub mod records;

use std::cell::Cell;
use std::future::Future;

use sb_contracts::core::event_bus::{LearningEvent, ToolErrorDetails, ToolResultEvent};
use sb_contracts::learning::hooks::error_learning_hooks::{
    ErrorAnalysis, ErrorContext, ResolutionContext,
};
use sb_contracts::learning::types::{
    DEFAULT_LEARNING_CONFIG, Instinct, LearningConfig, ScopeFilterMode,
};
use sb_js::json::{self, Object, Value};
use sb_learning::agents::instinct_retriever::{InstinctRetriever, InstinctRetrieverOptions};
use sb_learning::learning::hooks::error_learning_hooks::{ErrorLearningHooks, RecoveryOffer};
use sb_learning::learning::matching::pattern_matcher::{PatternMatcher, ScopeContext};
use sb_learning::learning::pipeline::learning_pipeline::{LearningPipeline, TerminalVerdict};
use sb_learning::learning::scoring::confidence_scorer::ConfidenceScorer;
use sb_learning::learning::storage::learning_storage::{
    CreditFilter, InstinctCreditRecord, InstinctFilter, LearningStorage,
};
use sb_replay::TempDir;
use sb_rt::Bus;
use sb_sqlite::Db;

pub struct World {
    pub dir: TempDir,
    pub db: Db,
    pub path: String,
    pub storage: LearningStorage,
}

impl World {
    pub fn open_at(&self, path: &str) -> LearningStorage {
        let storage = LearningStorage::with_strada_home(
            self.db.clone(),
            path.to_owned(),
            self.dir.join("home"),
        );
        storage.initialize().unwrap();
        storage
    }

    /// Raw SQL on a second connection, on a database that no storage has opened.
    pub fn raw(&self, path: &str, statements: &[(&str, Vec<Value>)]) {
        let handle = self.db.open(path).unwrap();
        for (sql, params) in statements {
            let (sql, params) = ((*sql).to_owned(), params.clone());
            self.db
                .with(&handle, move |c| {
                    sb_sqlite::run(c, &sql, &params).map(|_| ())
                })
                .unwrap();
        }
        self.db.close(&handle).unwrap();
    }
}

/// Runs `test` on the logic thread with an initialized storage.
pub fn with_world<F, Fut>(test: F)
where
    F: FnOnce(World) -> Fut + 'static,
    Fut: Future<Output = ()> + 'static,
{
    sb_rt::run(async move {
        let dir = TempDir::new().unwrap();
        let db = Db::spawn().unwrap();
        let path = dir.join("learning.db");
        let storage = LearningStorage::with_strada_home(db.clone(), path.clone(), dir.join("home"));
        storage.initialize().unwrap();
        let closing = storage.clone();
        test(World {
            dir,
            db,
            path,
            storage,
        })
        .await;
        closing.close().unwrap();
    })
    .unwrap();
}

/// The config most of the originals give.
pub fn test_config() -> LearningConfig {
    let mut config = DEFAULT_LEARNING_CONFIG.clone();
    config.enabled = true;
    config.detection_interval_ms = 1000.0;
    config.evolution_interval_ms = 5000.0;
    config.min_confidence_for_creation = 0.5;
    config.batch_size = 5.0;
    config
}

pub fn pipeline_with(
    storage: &LearningStorage,
    config: LearningConfig,
    bus: Option<Bus<LearningEvent>>,
) -> LearningPipeline {
    LearningPipeline::new(storage.clone(), config, None, None, bus).unwrap()
}

/// `new LearningPipeline(storage)`.
pub fn pipeline(storage: &LearningStorage) -> LearningPipeline {
    pipeline_with(storage, DEFAULT_LEARNING_CONFIG.clone(), None)
}

pub fn matcher(storage: &LearningStorage) -> PatternMatcher {
    PatternMatcher::new(storage.clone(), Default::default())
}

/// The hooks over `pipeline`, not yet enabled.
pub fn hooks_over(storage: &LearningStorage, pipeline: &LearningPipeline) -> ErrorLearningHooks {
    ErrorLearningHooks::new(
        pipeline.clone(),
        matcher(storage),
        ConfidenceScorer::default(),
        storage.clone(),
    )
}

/// A pipeline and enabled hooks over it.
pub fn enabled_hooks(storage: &LearningStorage) -> (LearningPipeline, ErrorLearningHooks) {
    let pipeline = pipeline(storage);
    let hooks = hooks_over(storage, &pipeline);
    hooks.enable();
    (pipeline, hooks)
}

thread_local!(static NEXT: Cell<u32> = const { Cell::new(0) });

pub fn next() -> u32 {
    NEXT.with(|n| {
        n.set(n.get() + 1);
        n.get()
    })
}

/// An instinct from the JSON members `over` on an active `error_fix` rule made now.
pub fn instinct(over: &str) -> Instinct {
    let now = sb_rt::date_now();
    let base = format!(
        r#"{{"id":"instinct_made_{}","name":"Test","type":"error_fix","status":"active",
        "confidence":0.8,"triggerPattern":"CS0246","action":"Do the thing","contextConditions":[],
        "stats":{{"timesSuggested":0,"timesApplied":0,"timesFailed":0,"successRate":0,"averageExecutionMs":0}},
        "createdAt":{now},"updatedAt":{now},"sourceTrajectoryIds":[],"tags":[]}}"#,
        next()
    );
    let mut made = json::parse(&base).unwrap().as_object().unwrap().clone();
    let over = json::parse(&format!("{{{over}}}")).unwrap();
    for (key, value) in over.as_object().unwrap().iter() {
        made.insert(key.clone(), value.clone());
    }
    records::instinct(&Value::Object(made))
}

/// Stores `made` and gives it as the storage reads it.
pub fn store(storage: &LearningStorage, made: &Instinct) -> Instinct {
    storage.create_instinct(made, None).unwrap();
    get(storage, &made.id)
}

pub fn get(storage: &LearningStorage, id: &str) -> Instinct {
    storage.get_instinct(id).unwrap().unwrap()
}

pub fn all(storage: &LearningStorage) -> Vec<Instinct> {
    storage.get_instincts(&InstinctFilter::default()).unwrap()
}

pub fn credits(storage: &LearningStorage, id: &str) -> Vec<InstinctCreditRecord> {
    storage
        .get_instinct_credits(&CreditFilter {
            instinct_id: Some(id.to_owned()),
            ..Default::default()
        })
        .unwrap()
}

/// The rows that record a rule shown and not used.
pub fn penalties(storage: &LearningStorage, id: &str) -> usize {
    credits(storage, id).iter().filter(|c| !c.applied).count()
}

pub fn context(tool: &str, output: &str, session: &str) -> ErrorContext {
    ErrorContext {
        tool_name: tool.to_owned(),
        error_output: output.into(),
        analysis: ErrorAnalysis {
            has_errors: true,
            error_count: 1.0,
            summary: "1 error".into(),
            recovery_injection: "".into(),
            learned_solutions: None,
        },
        session_id: session.to_owned(),
        task_run_id: None,
        user_id: None,
        timestamp: sb_rt::date_now(),
        file_path: None,
        metadata: None,
    }
}

/// A resolution that reports nothing about the guidance.
pub fn resolution(context: &ErrorContext, action: &str, success: bool) -> ResolutionContext {
    ResolutionContext {
        error_context: context.clone(),
        action: action.into(),
        success,
        resolution_tool: None,
        resolution_time_ms: None,
        attempts: None,
        applied_instinct_ids: None,
        task_run_id: None,
        correlation_id: None,
        derivation: None,
    }
}

/// A successful resolution of the offer, reporting `applied`.
pub fn reported(
    context: &ErrorContext,
    offer: &RecoveryOffer,
    action: &str,
    applied: Option<&[&str]>,
) -> ResolutionContext {
    let mut made = resolution(context, action, true);
    made.correlation_id = Some(offer.correlation_id.clone());
    made.applied_instinct_ids = applied.map(|ids| ids.iter().map(|s| (*s).to_owned()).collect());
    made
}

pub async fn resolve(hooks: &ErrorLearningHooks, resolution: ResolutionContext) {
    hooks.on_after_error_resolution(resolution).await.unwrap();
}

pub fn offered(offer: &RecoveryOffer) -> Vec<String> {
    offer
        .suggestions
        .iter()
        .filter_map(|m| m.instinct.as_ref().map(|i| i.id.clone()))
        .collect()
}

/// A successful tool result that carried `applied`.
pub fn event(session: &str, run: Option<&str>, tool: &str, applied: &[&str]) -> ToolResultEvent {
    ToolResultEvent {
        session_id: session.to_owned(),
        tool_name: tool.to_owned(),
        input: Object::new().into(),
        output: "ok".into(),
        success: true,
        error_details: None,
        retry_count: None,
        task_run_id: run.map(str::to_owned),
        applied_instinct_ids: Some(applied.iter().map(|s| (*s).to_owned()).collect()),
        timestamp: sb_rt::date_now(),
    }
}

/// The same, failed with `message`.
pub fn failed(mut event: ToolResultEvent, category: &str, message: &str) -> ToolResultEvent {
    event.success = false;
    event.output = message.into();
    event.error_details = Some(ToolErrorDetails {
        code: None,
        category: category.to_owned(),
        message: message.into(),
        file: None,
        line: None,
    });
    event
}

pub fn input(key: &str, value: &str) -> Object {
    let mut made = Object::new();
    made.insert(sb_js::JsString::from(key), Value::from(value));
    made
}

pub async fn handle(pipeline: &LearningPipeline, event: ToolResultEvent) {
    pipeline.handle_tool_result(event).await.unwrap();
}

/// `clearRunInstinctCredits` with a terminal verdict.
pub fn settle(
    pipeline: &LearningPipeline,
    session: &str,
    success: bool,
    verdict_score: Option<f64>,
    run: Option<&str>,
) {
    pipeline
        .clear_run_instinct_credits(
            session,
            Some(TerminalVerdict {
                success,
                verdict_score,
            }),
            run,
        )
        .unwrap();
}

/// A project-wide retrieval scope with no recency or scope boost unless `scope_boost` gives one.
pub fn scope(project: &str, user: Option<&str>, scope_boost: f64) -> ScopeContext {
    ScopeContext {
        project_path: project.to_owned(),
        scope_filter: ScopeFilterMode::ProjectAndUniversal,
        user_id: user.map(str::to_owned),
        max_age_days: None,
        recency_boost: 1.0,
        scope_boost,
        current_boot_count: None,
        current_session_id: None,
    }
}

/// The ids `InstinctRetriever` matches for `task`, over a matcher of `storage`.
pub async fn retrieved(
    storage: &LearningStorage,
    scope: ScopeContext,
    task: &str,
    user: Option<&str>,
) -> Vec<String> {
    retriever(storage, scope)
        .get_matched_instincts(task.into(), Some(5.0), user.map(str::to_owned))
        .await
        .unwrap()
        .into_iter()
        .map(|i| i.id)
        .collect()
}

pub fn retriever(storage: &LearningStorage, scope: ScopeContext) -> InstinctRetriever {
    InstinctRetriever::new(
        matcher(storage),
        InstinctRetrieverOptions {
            scope_context: Some(scope),
            storage: Some(storage.clone()),
            ..Default::default()
        },
    )
}
