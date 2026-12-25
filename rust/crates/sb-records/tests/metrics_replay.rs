//! Sessions recorded from `src/metrics/metrics-storage.ts` and `metrics-recorder.ts`
//! (`rust/fixtures/sb-records/W4-REC2/record-metrics.ts`), logged lines and dumps included.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;
mod rec2_common;

use std::rc::Rc;

use common::{TempDir, dump};
use rec2_common::*;
use sb_contracts::agents::agent_state::AgentPhase;
use sb_js::json::{Object, Value};
use sb_records::host::test_hooks::{set_now, set_random_byte};
use sb_records::metrics::metrics_recorder::{MetricsRecorder, Retrieval, TaskEnd, TaskStart};
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_records::metrics::metrics_types::*;
use sb_records::store_error::StoreError;
use sb_replay::{Outcome, assert_replay};

struct Session {
    dir: TempDir,
    db: sb_sqlite::Db,
    storage: Rc<MetricsStorage>,
    recorder: MetricsRecorder,
    logged: usize,
}

fn open(dir: &TempDir, db: &sb_sqlite::Db) -> (Rc<MetricsStorage>, MetricsRecorder) {
    let storage = Rc::new(
        MetricsStorage::new(db.clone(), dir.join("db/store.db")).with_strada_home(dir.join("home")),
    );
    let recorder = MetricsRecorder::new(storage.clone());
    (storage, recorder)
}

fn task_metric(o: &Object) -> TaskMetric {
    let text = |key: &str| str_of(o.get(key).unwrap_or(&Value::Undefined));
    let n = |key: &str| opt_num(o.get(key)).unwrap();
    TaskMetric {
        id: text("id"),
        session_id: text("sessionId"),
        parent_task_id: opt_str(o.get("parentTaskId")),
        // The type allows these three words only.
        task_type: TaskType::parse(&text("taskType")).unwrap(),
        task_description: js_of(o.get("taskDescription").unwrap()),
        completion_status: CompletionStatus::parse(&text("completionStatus")).unwrap(),
        paor_iterations: n("paorIterations"),
        tool_call_count: n("toolCallCount"),
        instinct_ids: o.get("instinctIds").unwrap().clone(),
        instinct_count: n("instinctCount"),
        started_at: n("startedAt"),
        completed_at: n("completedAt"),
        duration_ms: n("durationMs"),
    }
}

fn metric_value(m: &TaskMetric) -> Value {
    object(vec![
        ("id", m.id.as_str().into()),
        ("sessionId", m.session_id.as_str().into()),
        (
            "parentTaskId",
            m.parent_task_id
                .as_deref()
                .map_or(Value::Undefined, Value::from),
        ),
        ("taskType", m.task_type.as_str().into()),
        ("taskDescription", m.task_description.clone().into()),
        ("completionStatus", m.completion_status.as_str().into()),
        ("paorIterations", m.paor_iterations.into()),
        ("toolCallCount", m.tool_call_count.into()),
        ("instinctIds", m.instinct_ids.clone()),
        ("instinctCount", m.instinct_count.into()),
        ("startedAt", m.started_at.into()),
        ("completedAt", m.completed_at.into()),
        ("durationMs", m.duration_ms.into()),
    ])
}

fn retrieval_metric(o: &Object) -> RetrievalMetric {
    let n = |key: &str| opt_num(o.get(key)).unwrap();
    RetrievalMetric {
        id: str_of(o.get("id").unwrap()),
        retrieval_time_ms: n("retrievalTimeMs"),
        candidates_loaded: n("candidatesLoaded"),
        instincts_scanned: n("instinctsScanned"),
        scope_filtered: n("scopeFiltered"),
        insights_returned: n("insightsReturned"),
        recorded_at: n("recordedAt"),
    }
}

fn retrieval_value(m: &RetrievalMetric) -> Value {
    object(vec![
        ("id", m.id.as_str().into()),
        ("retrievalTimeMs", m.retrieval_time_ms.into()),
        ("candidatesLoaded", m.candidates_loaded.into()),
        ("instinctsScanned", m.instincts_scanned.into()),
        ("scopeFiltered", m.scope_filtered.into()),
        ("insightsReturned", m.insights_returned.into()),
        ("recordedAt", m.recorded_at.into()),
    ])
}

fn filter(value: &Value) -> MetricsFilter {
    let o = fields(value);
    MetricsFilter {
        session_id: opt_str(o.get("sessionId")),
        task_type: opt_str(o.get("taskType")).and_then(|w| TaskType::parse(&w)),
        completion_status: opt_str(o.get("completionStatus"))
            .and_then(|w| CompletionStatus::parse(&w)),
        since: opt_num(o.get("since")),
        until: opt_num(o.get("until")),
        limit: opt_num(o.get("limit")),
    }
}

fn start(value: &Value) -> TaskStart {
    let o = fields(value);
    TaskStart {
        session_id: str_of(o.get("sessionId").unwrap()),
        task_description: js_of(o.get("taskDescription").unwrap()),
        task_type: TaskType::parse(&str_of(o.get("taskType").unwrap())).unwrap(),
        parent_task_id: opt_str(o.get("parentTaskId")),
        instinct_ids: o.get("instinctIds").map(strings),
    }
}

fn end(value: &Value) -> TaskEnd {
    let o = fields(value);
    TaskEnd {
        agent_phase: AgentPhase::parse(&str_of(o.get("agentPhase").unwrap())).unwrap(),
        iterations: opt_num(o.get("iterations")).unwrap(),
        tool_call_count: opt_num(o.get("toolCallCount")).unwrap(),
        hit_max_iterations: o.get("hitMaxIterations").and_then(Value::as_bool),
        terminated_by_iteration_budget: o
            .get("terminatedByIterationBudget")
            .and_then(Value::as_bool),
    }
}

fn retrieval(value: &Value) -> Retrieval {
    let o = fields(value);
    let n = |key: &str| opt_num(o.get(key)).unwrap();
    Retrieval {
        retrieval_time_ms: n("retrievalTimeMs"),
        candidates_loaded: n("candidatesLoaded"),
        instincts_scanned: n("instinctsScanned"),
        scope_filtered: n("scopeFiltered"),
        insights_returned: n("insightsReturned"),
    }
}

fn byte(value: &Value) {
    set_random_byte(Some(num(value) as u8));
}

impl Session {
    fn run(&mut self, step: &[Value]) -> Result<Value, StoreError> {
        let op = str_of(&step[0]);
        let args = &step[1..];
        let a = |i: usize| arg(args, i);
        let done = |()| undefined();
        let st = self.storage.clone();
        Ok(match op.as_str() {
            "now" => {
                set_now(Some(num(a(0))));
                undefined()
            }
            "init" => st.initialize().map(done)?,
            "close" => st.close().map(done)?,
            "new" => {
                (self.storage, self.recorder) = open(&self.dir, &self.db);
                undefined()
            }
            "task" => st
                .record_task_metric(&task_metric(fields(a(0))))
                .map(done)?,
            "retrieval" => st
                .record_retrieval_metric(&retrieval_metric(fields(a(0))))
                .map(done)?,
            "tasks" => Value::Array(
                st.get_task_metrics(&filter(a(0)))?
                    .iter()
                    .map(metric_value)
                    .collect(),
            ),
            "aggregation" => {
                let g = st.get_aggregation(&filter(a(0)))?;
                object(vec![
                    ("totalTasks", g.total_tasks.into()),
                    ("successCount", g.success_count.into()),
                    ("failureCount", g.failure_count.into()),
                    ("partialCount", g.partial_count.into()),
                    ("completionRate", g.completion_rate.into()),
                    ("avgIterations", g.avg_iterations.into()),
                    ("avgToolCalls", g.avg_tool_calls.into()),
                    ("tasksWithInstincts", g.tasks_with_instincts.into()),
                    ("instinctReusePct", g.instinct_reuse_pct.into()),
                    (
                        "avgInstinctsPerInformedTask",
                        g.avg_instincts_per_informed_task.into(),
                    ),
                ])
            }
            "retrievals" => Value::Array(
                st.get_retrieval_metrics(opt_num(Some(a(0))))?
                    .iter()
                    .map(retrieval_value)
                    .collect(),
            ),
            "retrievalAggregation" => {
                let g = st.get_retrieval_aggregation(opt_num(Some(a(0))))?;
                object(vec![
                    ("retrievals", g.retrievals.into()),
                    ("avgRetrievalTimeMs", g.avg_retrieval_time_ms.into()),
                    ("avgCandidatesLoaded", g.avg_candidates_loaded.into()),
                    ("avgInstinctsScanned", g.avg_instincts_scanned.into()),
                    ("avgInsightsReturned", g.avg_insights_returned.into()),
                ])
            }
            "leaderboard" => Value::Array(
                st.get_instinct_leaderboard(opt_num(Some(a(0))))?
                    .into_iter()
                    .map(|e| {
                        object(vec![
                            ("instinctId", e.instinct_id),
                            ("usageCount", e.usage_count.into()),
                            ("taskSuccessRate", e.task_success_rate.into()),
                        ])
                    })
                    .collect(),
            ),
            "retain" => st.apply_retention(opt_num(Some(a(0)))).map(done)?,
            "start" => {
                byte(a(0));
                self.recorder.start_task(start(a(1))).into()
            }
            "end" => {
                self.recorder.end_task(&str_of(a(0)), end(a(1)));
                undefined()
            }
            "retrieved" => {
                byte(a(0));
                self.recorder.record_retrieval_metrics(retrieval(a(1)));
                undefined()
            }
            "sql" => {
                exec(&self.dir.join("db/store.db"), &str_of(a(0)))?;
                undefined()
            }
            "dump" => dump(&self.dir.join("db/store.db")),
            other => panic!("no step {other}"),
        })
    }
}

/// The lines logged since the last look.
fn lines(logged: &mut usize, root: &str) -> Vec<Value> {
    let ring = sb_log::get_log_ring_buffer();
    let fresh = ring
        .iter()
        .skip(*logged)
        .map(|entry| {
            let meta = entry.meta.clone().map_or(Value::Null, Value::Object);
            let meta = sb_js::json::stringify(&meta).unwrap().replace(root, "$T");
            object(vec![
                ("level", format!("{:?}", entry.level).to_lowercase().into()),
                ("message", entry.message.clone().into()),
                ("meta", sb_js::json::parse(&meta).unwrap()),
            ])
        })
        .collect();
    *logged = ring.len();
    fresh
}

#[test]
fn metrics_sessions_replay() {
    let logs = TempDir::new();
    sb_log::create_logger("debug", &logs.join("log")).unwrap();
    let report = assert_replay(&fixtures().join("metrics.json"), |case| {
        let (steps, from) = session(case);
        set_now(Some(START));
        let dir = TempDir::new();
        std::fs::create_dir_all(dir.join("home")).unwrap();
        if let Some(from) = from {
            std::fs::create_dir_all(dir.join("db")).unwrap();
            std::fs::copy(committed(&from), dir.join("db/store.db")).unwrap();
        }
        let db = sb_sqlite::Db::spawn().unwrap();
        let (storage, recorder) = open(&dir, &db);
        let mut logged = 0;
        lines(&mut logged, dir.path());
        let mut s = Session {
            dir,
            db,
            storage,
            recorder,
            logged,
        };
        let out: Vec<Value> = steps
            .iter()
            .map(|step| {
                let outcome = match s.run(step) {
                    Ok(value) => gave(value),
                    Err(e) => thrown(e.name(), &e.to_string(), s.dir.path()),
                };
                let said = lines(&mut s.logged, s.dir.path());
                match outcome.as_object() {
                    Some(o) if !said.is_empty() => {
                        let mut o = o.clone();
                        o.insert("logs", said);
                        Value::Object(o)
                    }
                    _ => outcome,
                }
            })
            .collect();
        s.storage.close().unwrap();
        Outcome::Ok(Value::Array(out))
    });
    println!("{report}");
}
