//! Shared by the `lrn3_pipeline*` tests: a pipeline over a real storage on a temp database, and
//! builders of invented rows and events.

#![allow(dead_code, unused_imports)]

#[path = "../common/records.rs"]
pub mod records;

use std::cell::RefCell;
use std::rc::Rc;

pub use sb_contracts::core::event_bus::{
    FeedbackReactionEvent, FeedbackReactionType, FeedbackSource as EventSource, LearningEvent,
    ToolErrorDetails, ToolResultEvent, typed_event_bus,
};
pub use sb_contracts::learning::types::*;
pub use sb_js::json;
pub use sb_learning::learning::pipeline::learning_pipeline::*;
pub use sb_learning::learning::storage::learning_storage::*;
pub use sb_rt::sleep;
pub use sb_rt::{Bus, Handled, date_now};

use sb_replay::TempDir;
use sb_sqlite::Db;

pub const DAY: f64 = 86_400_000.0;

/// The configuration of the original's `beforeEach`.
pub fn config() -> LearningConfig {
    LearningConfig {
        enabled: true,
        detection_interval_ms: 1000.0,
        evolution_interval_ms: 5000.0,
        min_confidence_for_creation: 0.5,
        batch_size: 5.0,
        ..DEFAULT_LEARNING_CONFIG.clone()
    }
}

#[derive(Clone)]
pub struct Env {
    dir: Rc<TempDir>,
    pub db: Db,
    pub path: String,
    pub storage: LearningStorage,
    pub pipeline: LearningPipeline,
}

impl Env {
    fn open() -> Env {
        let dir = TempDir::new().unwrap();
        let db = Db::spawn().unwrap();
        let path = dir.join("learning.db");
        let storage = LearningStorage::with_strada_home(db.clone(), path.clone(), dir.join("home"));
        storage.initialize().unwrap();
        let pipeline = make(&storage, config());
        Env {
            dir: Rc::new(dir),
            db,
            path,
            storage,
            pipeline,
        }
    }

    /// The rows of a `SELECT`, on a second connection.
    pub fn select(&self, sql: &str) -> Vec<json::Object> {
        self.storage.flush().unwrap();
        let handle = self.db.open(&self.path).unwrap();
        let sql = sql.to_owned();
        let rows = self
            .db
            .with(&handle, move |c| sb_sqlite::all(c, &sql, &[]))
            .unwrap();
        self.db.close(&handle).unwrap();
        rows
    }

    pub fn stats(&self) -> LearningStats {
        self.storage.flush().unwrap();
        self.pipeline.get_stats().unwrap()
    }

    pub fn put(&self, instinct: &Instinct) {
        self.storage.create_instinct(instinct, None).unwrap();
    }

    pub fn get(&self, id: &str) -> Instinct {
        self.storage.get_instinct(id).unwrap().expect(id)
    }

    pub fn has(&self, id: &str) -> bool {
        self.storage.get_instinct(id).unwrap().is_some()
    }

    pub fn all(&self) -> Vec<Instinct> {
        self.storage.get_instincts(&filter()).unwrap()
    }

    pub fn of_type(&self, r#type: &str) -> Vec<Instinct> {
        self.storage
            .get_instincts(&InstinctFilter {
                r#type: Some(r#type.into()),
                ..filter()
            })
            .unwrap()
    }

    pub fn count(&self) -> f64 {
        self.storage.count_instincts().unwrap()
    }

    pub fn logs(&self, id: &str) -> Vec<LifecycleEntry> {
        self.storage
            .get_lifecycle_logs(&LifecycleFilter {
                instinct_id: Some(id.to_owned()),
                since: None,
                limit: None,
            })
            .unwrap()
    }

    pub fn latest_trajectory(&self) -> Trajectory {
        self.storage.flush().unwrap();
        self.storage
            .get_trajectories(&TrajectoryQuery {
                since: None,
                limit: Some(1.0),
            })
            .unwrap()
            .remove(0)
    }

    pub async fn tool(&self, event: ToolResultEvent) {
        self.pipeline.handle_tool_result(event).await.unwrap();
    }

    pub fn end_run(&self, session: &str, success: Option<bool>) {
        self.pipeline
            .clear_run_instinct_credits(
                session,
                success.map(|success| TerminalVerdict {
                    success,
                    verdict_score: None,
                }),
                None,
            )
            .unwrap();
    }

    pub async fn consider(
        &self,
        r#type: &str,
        trigger: &str,
        action: &str,
        tool: Option<&str>,
    ) -> Option<Instinct> {
        consider(&self.pipeline, r#type, trigger, action, tool).await
    }
}

pub async fn consider(
    pipeline: &LearningPipeline,
    r#type: &str,
    trigger: &str,
    action: &str,
    tool: Option<&str>,
) -> Option<Instinct> {
    let mut params = ConsiderInstinct::new(r#type.into(), trigger, action);
    params.tool_name = tool.map(str::to_owned);
    pipeline.consider_instinct_creation(params).await.unwrap()
}

pub fn filter() -> InstinctFilter {
    InstinctFilter {
        status: None,
        r#type: None,
        min_confidence: None,
        visible_to: None,
        with_embedding: None,
    }
}

pub fn make(storage: &LearningStorage, config: LearningConfig) -> LearningPipeline {
    LearningPipeline::new(storage.clone(), config, None, None, None).unwrap()
}

pub fn with_bus(storage: &LearningStorage) -> (LearningPipeline, Bus<LearningEvent>) {
    let bus = typed_event_bus::<LearningEvent>();
    let pipeline =
        LearningPipeline::new(storage.clone(), config(), None, None, Some(bus.clone())).unwrap();
    (pipeline, bus)
}

/// The lifecycle events emitted under `name`.
pub fn heard(
    bus: &Bus<LearningEvent>,
    name: &'static str,
) -> Rc<RefCell<Vec<InstinctLifecycleEvent>>> {
    let events: Rc<RefCell<Vec<InstinctLifecycleEvent>>> = Rc::default();
    let sink = events.clone();
    let listener: sb_rt::BusListener<LearningEvent> = Rc::new(move |event| {
        if let LearningEvent::InstinctCoolingStarted(e)
        | LearningEvent::InstinctDeprecated(e)
        | LearningEvent::InstinctPromoted(e)
        | LearningEvent::InstinctQuarantined(e) = event
        {
            sink.borrow_mut().push((**e).clone());
        }
        Handled::Done(Ok(()))
    });
    bus.on(name, &listener);
    events
}

pub fn react(bus: &Bus<LearningEvent>, up: bool, id: &str, user: &str, source: EventSource) {
    bus.emit(&LearningEvent::FeedbackReaction(FeedbackReactionEvent {
        r#type: if up {
            FeedbackReactionType::ThumbsUp
        } else {
            FeedbackReactionType::ThumbsDown
        },
        instinct_ids: vec![id.to_owned()],
        user_id: Some(user.to_owned()),
        source,
        channel: "test".to_owned(),
        timestamp: date_now(),
        run_id: None,
        requester_user_id: None,
        warned_rules: None,
    }));
}

/// Runs `test` on a fresh environment, then stops the pipeline and closes the storage.
pub fn run<F, Fut>(test: F)
where
    F: FnOnce(Env) -> Fut + 'static,
    Fut: Future<Output = ()> + 'static,
{
    sb_rt::run(async move {
        let env = Env::open();
        test(env.clone()).await;
        env.pipeline.stop();
        let _ = env.storage.close();
    })
    .unwrap();
}

/// An instinct from the members of the original's object literal.
pub fn record(literal: &str) -> Instinct {
    let mut instinct = records::instinct(&json::parse(literal).unwrap());
    instinct.created_at = date_now();
    instinct.updated_at = date_now();
    instinct
}

/// An instinct with no context condition.
pub fn inst(id: &str, r#type: &str, status: &str, confidence: f64) -> Instinct {
    let mut held = record(&format!(
        r#"{{"id":"{id}","name":"{id}","type":"{type}","status":"{status}","confidence":{confidence},"triggerPattern":"pattern {id}","action":"action {id}","contextConditions":[]}}"#
    ));
    held.stats = counts(0.0, 0.0, 0.0, 0.0);
    held
}

pub fn counts(suggested: f64, applied: f64, failed: f64, rate: f64) -> InstinctStats {
    InstinctStats {
        times_suggested: suggested,
        times_applied: applied,
        times_failed: failed,
        success_rate: rate,
        ..Default::default()
    }
}

pub fn condition(kind: &str, value: &str) -> ContextCondition {
    record(&format!(
        r#"{{"id":"x","contextConditions":[{{"id":"ctx_{value}","type":"{kind}","value":"{value}","match":"include"}}]}}"#
    ))
    .context_conditions
    .remove(0)
}

pub fn object(literal: &str) -> json::Object {
    json::parse(literal).unwrap().as_object().cloned().unwrap()
}

pub fn event(
    session: &str,
    tool: &str,
    input: &str,
    output: &str,
    success: bool,
) -> ToolResultEvent {
    ToolResultEvent {
        session_id: session.to_owned(),
        tool_name: tool.to_owned(),
        input: object(input).into(),
        output: output.into(),
        success,
        error_details: None,
        retry_count: None,
        task_run_id: None,
        applied_instinct_ids: None,
        timestamp: date_now(),
    }
}

/// A result of a run that was given `ids`.
pub fn applied(session: &str, tool: &str, ids: &[&str], success: bool) -> ToolResultEvent {
    let mut e = event(
        session,
        tool,
        "{}",
        if success { "ok" } else { "boom" },
        success,
    );
    e.applied_instinct_ids = Some(ids.iter().map(|id| (*id).to_owned()).collect());
    e
}

pub fn missing_type() -> ToolErrorDetails {
    ToolErrorDetails {
        code: Some("CS0246".to_owned()),
        category: "missing_type".to_owned(),
        message: "CS0246: Type not found".into(),
        file: None,
        line: None,
    }
}

/// A trajectory from the members of the original's object literal.
pub fn trajectory(session: &str, task: &str, steps: &str, outcome: &str) -> TrajectoryRecord {
    let read = records::trajectory(
        &json::parse(&format!(
            r#"{{"id":"t","sessionId":"s","steps":{steps},"outcome":{outcome}}}"#
        ))
        .unwrap(),
    );
    TrajectoryRecord {
        session_id: session.to_owned(),
        chat_id: None,
        task_run_id: None,
        user_id: None,
        project_id: None,
        task_description: task.into(),
        steps: read.steps,
        outcome: read.outcome,
        applied_instinct_ids: None,
    }
}
