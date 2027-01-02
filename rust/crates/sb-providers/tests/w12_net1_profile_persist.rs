//! A profile store whose persistence fails, against
//! `fixtures/sb-net/W12-NET1/profile-persist.ts`.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionRole, ExecutionTraceSource, PhaseOutcome, PhaseOutcomeStatus,
    TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_js::json::{self, Object, Value};
use sb_providers::agents::providers::dynamic_behavioral_profiles::{
    DynamicBehavioralProfileStore, ProfileAccumulatorRow, ProfilePersist,
};
use sb_rt::{Task, run};

fn rows(rows: &[ProfileAccumulatorRow]) -> Value {
    let row = |r: &ProfileAccumulatorRow| {
        let mut object = Object::new();
        object.insert("key", r.key.as_str());
        object.insert("dimension", r.dimension.as_str());
        object.insert("ema", Value::Number(r.ema));
        object.insert("samples", Value::Number(r.samples));
        object.insert("updatedAt", Value::Number(r.updated_at));
        object.insert("observations", Value::Number(r.observations.unwrap()));
        Value::Object(object)
    };
    Value::Array(rows.iter().map(row).collect())
}

#[derive(Default)]
struct Broken {
    seen: RefCell<Vec<Value>>,
    loads: Cell<u32>,
    saves: Cell<u32>,
}

impl Broken {
    fn note(&self, what: Vec<Value>) {
        self.seen.borrow_mut().push(Value::Array(what));
    }
}

fn failed<T: Clone + 'static>(why: &str) -> Task<Result<T, AppError>> {
    let task = Task::pending();
    task.settle(Err(AppError::new(why)));
    task
}

impl ProfilePersist for Broken {
    fn load(&self) -> Task<Result<Vec<ProfileAccumulatorRow>, AppError>> {
        self.loads.set(self.loads.get() + 1);
        self.note(vec!["load".into(), f64::from(self.loads.get()).into()]);
        failed("the disk is gone")
    }

    fn save(&self, given: Vec<ProfileAccumulatorRow>) -> Task<Result<(), AppError>> {
        self.saves.set(self.saves.get() + 1);
        let count = f64::from(self.saves.get()).into();
        self.note(vec!["save".into(), count, rows(&given)]);
        if self.saves.get() == 1 {
            return failed("the disk is full");
        }
        let task = Task::pending();
        task.settle(Ok(()));
        task
    }
}

#[test]
fn a_failed_load_and_a_failed_save_are_taken_as_the_original_takes_them() {
    run(async {
        let persist = Rc::new(Broken::default());
        let store = DynamicBehavioralProfileStore::new(Some(persist.clone()));
        let step = |name: &str| persist.note(vec![name.into(), rows(&store.to_rows())]);
        store.initialize().await;
        step("initialized");
        store.flush().await;
        step("flushed with nothing to save");
        store.ingest(&PhaseOutcome {
            provider: "claude".to_owned(),
            model: Some("claude-opus-4-8".to_owned()),
            model_unconfirmed: None,
            role: ExecutionRole::Executor,
            phase: ExecutionPhase::Executing,
            source: ExecutionTraceSource::SupervisorStrategy,
            status: PhaseOutcomeStatus::Approved,
            reason: "".into(),
            task: TaskClassification {
                r#type: TaskType::CodeGeneration,
                complexity: TaskComplexity::Moderate,
                criticality: TaskCriticality::Medium,
            },
            timestamp: 1000.0,
            identity_key: None,
            chat_id: None,
            task_run_id: None,
            telemetry: None,
            awaits_owner: None,
        });
        step("ingested");
        store.flush().await;
        step("after the save that failed");
        store.flush().await;
        step("after the save that took");
        store.flush().await;
        step("with nothing left");
        let recorded = sb_replay::fixture_str!("sb-net/W12-NET1/profile-persist.json");
        let recorded = json::parse(recorded).unwrap();
        let seen = Value::Array(persist.seen.borrow().clone());
        assert_eq!(
            json::stringify(&seen).unwrap(),
            json::stringify(&recorded).unwrap()
        );
    })
    .unwrap();
}
