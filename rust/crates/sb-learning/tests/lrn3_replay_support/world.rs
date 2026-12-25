//! The world of one case: the storage, the pipeline, the hooks and the fakes they are given.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::core::event_bus::{
    FeedbackReactionEvent, FeedbackReactionType, LearningEvent, WarnedRule,
};
use sb_contracts::learning::types::{
    CorrectionRecord, ErrorCategory, ErrorDetails, FeedbackSource, Instinct, PatternMatch,
};
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::rag::types::{EmbeddingBatch, EmbeddingUsage};
use sb_contracts::vault::vault_interface::DevKnowledgeNoteWriter;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_learning::learning::hooks::error_learning_hooks::ErrorLearningHooks;
use sb_learning::learning::matching::pattern_matcher::{PatternMatcher, PatternMatcherOptions};
use sb_learning::learning::pipeline::learning_pipeline::*;
use sb_learning::learning::scoring::confidence_scorer::{ConfidenceScorer, ConfidenceScorerConfig};
use sb_learning::learning::storage::json_records as json_of;
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_replay::TempDir;
use sb_rt::{Bus, Handled, Task, set_immediate, sleep, start};
use sb_sqlite::{Db, Handle};

use super::inputs::*;
use crate::records::{Shape, get, instinct, number, string, text};

type Log = Rc<RefCell<Vec<Value>>>;
pub(super) type Answer = Result<Value, String>;
type Held = Box<dyn FnOnce() -> Result<(), AppError>>;

fn list(items: Vec<Value>) -> Value {
    Value::Array(items)
}

fn texts(items: &[String]) -> Value {
    json_of::string_array(items)
}

struct Embedder(Log);

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Embedder {
    fn name(&self) -> String {
        "fake".to_owned()
    }

    fn dimensions(&self) -> f64 {
        4.0
    }

    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        self.0.borrow_mut().push(list(vec![
            "embed".into(),
            list(texts.iter().cloned().map(Value::String).collect()),
        ]));
        let all: Vec<String> = texts.iter().map(JsString::to_string_lossy).collect();
        if all.iter().any(|t| t.contains("NOEMBED")) {
            return Err(AppError::new("no embedding"));
        }
        let embeddings = texts
            .iter()
            .zip(&all)
            .map(|(t, s)| {
                let units: Vec<u16> = s.encode_utf16().collect();
                vec![
                    (t.len() % 7) as f64,
                    f64::from(units.first().copied().unwrap_or(0) % 5),
                    1.0,
                    if s.contains("error") { 3.0 } else { 0.0 },
                ]
            })
            .collect();
        Ok(EmbeddingBatch {
            embeddings,
            usage: EmbeddingUsage {
                total_tokens: texts.len() as f64,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

struct Writer(Log);

impl DevKnowledgeNoteWriter for Writer {
    fn write_note<'a>(
        &'a self,
        rel_path: &'a str,
        content: &'a JsString,
    ) -> std::pin::Pin<Box<dyn Future<Output = bool> + 'a>> {
        self.0.borrow_mut().push(list(vec![
            "note".into(),
            rel_path.into(),
            Value::String(content.clone()),
        ]));
        Box::pin(async { true })
    }
}

#[derive(Clone)]
pub struct World {
    inner: Rc<Inner>,
}

struct Inner {
    t0: f64,
    dir: TempDir,
    db: Db,
    handle: Handle,
    storage: LearningStorage,
    calls: Log,
    events: Log,
    held: RefCell<Vec<Held>>,
    fired: RefCell<Vec<Task<Rc<Value>>>>,
    pipeline: RefCell<Option<LearningPipeline>>,
    hooks: RefCell<Option<Rc<ErrorLearningHooks>>>,
    bus: RefCell<Option<Bus<LearningEvent>>>,
    correlation: RefCell<String>,
    correlations: RefCell<Vec<String>>,
    last: RefCell<std::collections::HashMap<String, String>>,
    listening: Cell<bool>,
}

/// `await f()` of an async function: the one turn that costs, however little the function does.
async fn awaited<T: 'static>(future: impl Future<Output = T> + 'static) -> T {
    let done = start(async move { Rc::new(RefCell::new(Some(future.await))) }).await;
    done.take().unwrap()
}

pub(super) fn outcome(answer: Answer) -> Object {
    let mut out = Object::new();
    match answer {
        Ok(value) => out.insert(JsString::from("ok"), value),
        Err(message) => out.insert(JsString::from("err"), Value::from(message.as_str())),
    };
    out
}

pub(super) fn failed<E: std::fmt::Display>(error: E) -> String {
    error.to_string()
}

fn done<E: std::fmt::Display>(result: Result<(), E>) -> Answer {
    result.map(|()| Value::Null).map_err(failed)
}

/// A rule as the original's object, with the factors a stored one carries.
fn instinct_value(i: &Instinct) -> Value {
    let value = crate::records::instinct_value(i);
    let mut out = value.as_object().unwrap().clone();
    for (key, factor) in [
        ("factorRecency", i.factor_recency),
        ("factorConsistency", i.factor_consistency),
        ("factorScopeBreadth", i.factor_scope_breadth),
        ("factorUserValidation", i.factor_user_validation),
        ("factorCrossSession", i.factor_cross_session),
    ] {
        if let Some(factor) = factor {
            out.insert(JsString::from(key), Value::from(factor));
        }
    }
    Value::Object(out)
}

fn lifecycle_event(e: &sb_contracts::learning::types::InstinctLifecycleEvent) -> Value {
    Shape::new()
        .put("instinct", instinct_value(&e.instinct))
        .put("fromStatus", e.from_status.as_str())
        .put("toStatus", e.to_status.as_str())
        .put("reason", Value::String(e.reason.clone()))
        .put("timestamp", e.timestamp)
        .done()
}

fn match_value(m: &PatternMatch) -> Value {
    Shape::new()
        .put("id", m.id.as_str())
        .put("type", m.r#type.as_str())
        .put("confidence", m.confidence)
        .put("relevance", m.relevance)
        .maybe("instinct", m.instinct.as_ref().map(instinct_value))
        .put("matchReason", Value::String(m.match_reason.clone()))
        .put("matchedFields", texts(&m.matched_fields))
        .done()
}

fn trust(level: Option<sb_contracts::learning::types::TrustLevel>) -> Answer {
    let _ = level;
    Ok(Value::Null)
}

fn target(t: &Option<RepairTarget>) -> Value {
    match t {
        None => Value::Null,
        Some(RepairTarget::Path(v)) => Shape::new()
            .put("kind", "path")
            .put("value", Value::String(v.clone()))
            .done(),
        Some(RepairTarget::Command(v)) => Shape::new()
            .put("kind", "command")
            .put("value", Value::String(v.clone()))
            .done(),
    }
}

fn source(name: &str) -> FeedbackSource {
    FeedbackSource::parse(name).unwrap()
}

impl World {
    pub fn new(t0: f64) -> World {
        let dir = TempDir::new().unwrap();
        let db = Db::spawn().unwrap();
        let path = dir.join("learning.db");
        let storage = LearningStorage::with_strada_home(db.clone(), path.clone(), dir.join("home"));
        storage.initialize().unwrap();
        let handle = db.open(&path).unwrap();
        World {
            inner: Rc::new(Inner {
                t0,
                dir,
                db,
                handle,
                storage,
                calls: Log::default(),
                events: Log::default(),
                held: RefCell::default(),
                fired: RefCell::default(),
                pipeline: RefCell::default(),
                hooks: RefCell::default(),
                bus: RefCell::default(),
                correlation: RefCell::new("none".to_owned()),
                correlations: RefCell::default(),
                last: RefCell::default(),
                listening: Cell::new(false),
            }),
        }
    }

    pub fn close(&self) {
        if let Some(pipeline) = self.inner.pipeline.borrow().as_ref() {
            pipeline.stop();
        }
        self.inner.db.close(&self.inner.handle).unwrap();
        self.inner.storage.close().unwrap();
    }

    async fn settle(&self) {
        for _ in 0..3 {
            set_immediate().await;
        }
    }

    pub async fn step(&self, step: &Value) -> Value {
        let parts = step.as_array().unwrap();
        let op = parts[0].as_str().unwrap().to_string_lossy();
        let answer = self.call(step.clone()).await;
        if op != "fire" {
            self.settle().await;
        }
        let mut out = outcome(answer);
        let events = list(self.inner.events.borrow_mut().drain(..).collect());
        let calls = list(self.inner.calls.borrow_mut().drain(..).collect());
        out.insert(JsString::from("events"), events);
        out.insert(JsString::from("calls"), calls);
        // What a started call has written by the next line depends on its ticks.
        let tables = if op == "fire" {
            Value::Object(Object::new())
        } else {
            self.dump()
        };
        out.insert(JsString::from("tables"), tables);
        Value::Object(out)
    }

    fn query(&self, sql: String) -> Vec<Object> {
        self.inner
            .db
            .with(&self.inner.handle, move |c| sb_sqlite::all(c, &sql, &[]))
            .unwrap()
    }

    /// The tables that changed since the last call; seeded rows are only counted.
    fn dump(&self) -> Value {
        let mut changed = Object::new();
        let tables = self.query(
            "SELECT name, sql FROM sqlite_master WHERE type='table' ORDER BY name".to_owned(),
        );
        for table in tables {
            let member = |key: &str| {
                table
                    .get(key)
                    .and_then(Value::as_str)
                    .map(JsString::to_string_lossy)
                    .unwrap_or_default()
            };
            let name = member("name");
            let skipped = [
                "sqlite_",
                "schema_",
                "_",
                "migration",
                "evolution_proposals",
            ]
            .iter()
            .any(|p| name.starts_with(p));
            if skipped || name.contains("fts") {
                continue;
            }
            // The key of the scopes is a drawn id: the rules' own order is the one both sides share.
            let order = if name == "instinct_scopes" {
                "(SELECT rowid FROM instincts WHERE id = instinct_id), 2"
            } else if member("sql").to_lowercase().contains("without rowid") {
                "1, 2"
            } else {
                "rowid"
            };
            let mut seeds = 0;
            let mut rows = Vec::new();
            for mut row in self.query(format!("SELECT * FROM \"{name}\" ORDER BY {order}")) {
                let factors: Vec<JsString> = row
                    .iter()
                    .map(|(k, _)| k.clone())
                    .filter(|k| k.to_string_lossy().starts_with("factor"))
                    .collect();
                for key in factors {
                    row.remove(key);
                }
                let id = row.get("id").or_else(|| row.get("instinct_id"));
                let id = id.and_then(Value::as_str).map(JsString::to_string_lossy);
                if id.is_some_and(|id| id.starts_with("seed_")) {
                    seeds += 1;
                    continue;
                }
                rows.push(Value::Object(row));
            }
            if seeds > 0 {
                rows.insert(0, Shape::new().put("seeds", f64::from(seeds)).done());
            }
            let value = list(rows);
            let text = sb_js::json::stringify(&value).unwrap();
            let mut last = self.inner.last.borrow_mut();
            if text != last.get(&name).map_or("[]", String::as_str) {
                changed.insert(JsString::from(name.as_str()), value);
            }
            last.insert(name, text);
        }
        Value::Object(changed)
    }

    /// `$nth:k`, the k-th rule that is not seeded, and `$corr`, the last correlation id.
    fn resolve(&self, value: &Value) -> Value {
        match value {
            Value::String(s) => {
                let s = s.to_string_lossy();
                if let Some(n) = s.strip_prefix("$nth:") {
                    let rows = self.query("SELECT id FROM instincts ORDER BY rowid".to_owned());
                    let ids: Vec<Value> = rows
                        .iter()
                        .filter_map(|r| r.get("id"))
                        .filter(|id| {
                            !id.as_str()
                                .is_some_and(|i| i.to_string_lossy().starts_with("seed_"))
                        })
                        .cloned()
                        .collect();
                    let n: usize = n.parse().unwrap();
                    return ids.get(n).cloned().unwrap_or_else(|| "nobody".into());
                }
                if s == "$corr" {
                    return self.inner.correlation.borrow().as_str().into();
                }
                if let Some(n) = s.strip_prefix("$corr:") {
                    let all = self.inner.correlations.borrow();
                    return all
                        .get(n.parse::<usize>().unwrap())
                        .map_or("none", String::as_str)
                        .into();
                }
                value.clone()
            }
            Value::Array(items) => list(items.iter().map(|v| self.resolve(v)).collect()),
            Value::Object(object) => Value::Object(
                object
                    .iter()
                    .map(|(k, v)| (k.clone(), self.resolve(v)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }

    pub(super) fn storage(&self) -> LearningStorage {
        self.inner.storage.clone()
    }

    pub(super) fn pipeline(&self) -> LearningPipeline {
        self.inner.pipeline.borrow().clone().unwrap()
    }

    fn hooks(&self) -> Rc<ErrorLearningHooks> {
        self.inner.hooks.borrow().clone().unwrap()
    }

    fn create(&self, args: &Value) -> Answer {
        let config = config(args.get("config").unwrap_or(&Value::Null));
        let bus = get(args, "bus")
            .and_then(Value::as_bool)
            .filter(|b| *b)
            .map(|_| Bus::<LearningEvent>::new(|_| {}, sb_rt::date_now));
        if let Some(bus) = &bus {
            self.listen(bus);
        }
        self.inner.bus.replace(bus.clone());
        let embedder = get(args, "embed")
            .and_then(Value::as_bool)
            .filter(|b| *b)
            .map(|_| Rc::new(Embedder(self.inner.calls.clone())) as Rc<dyn IEmbeddingProvider>);
        let pipeline = LearningPipeline::new(
            self.inner.storage.clone(),
            config,
            embedder,
            get(args, "bayesian").map(bayesian),
            bus,
        )
        .map_err(failed)?;
        let storage = self.inner.storage.clone();
        let hooks = ErrorLearningHooks::new(
            pipeline.clone(),
            PatternMatcher::new(storage.clone(), PatternMatcherOptions::default()),
            ConfidenceScorer::new(ConfidenceScorerConfig::default()),
            storage,
        );
        self.inner.pipeline.replace(Some(pipeline));
        self.inner.hooks.replace(Some(Rc::new(hooks)));
        Ok(Value::Null)
    }

    fn listen(&self, bus: &Bus<LearningEvent>) {
        for name in [
            "instinct:cooling-started",
            "instinct:deprecated",
            "instinct:promoted",
            "instinct:quarantined",
            "instinct:scope_promoted",
            "instinct:age_expired",
        ] {
            let events = self.inner.events.clone();
            let listener: sb_rt::BusListener<LearningEvent> = Rc::new(move |event| {
                let value = match event {
                    LearningEvent::InstinctCoolingStarted(e)
                    | LearningEvent::InstinctDeprecated(e)
                    | LearningEvent::InstinctPromoted(e)
                    | LearningEvent::InstinctQuarantined(e) => lifecycle_event(e),
                    LearningEvent::InstinctScopePromoted(e) => Shape::new()
                        .put("instinct", instinct_value(&e.instinct))
                        .put("projectPath", e.project_path.as_str())
                        .put("promotedToUniversal", e.promoted_to_universal)
                        .put("distinctProjectCount", e.distinct_project_count)
                        .put("timestamp", e.timestamp)
                        .done(),
                    LearningEvent::InstinctAgeExpired(e) => Shape::new()
                        .put("instinctId", e.instinct_id.as_str())
                        .put("ageDays", e.age_days)
                        .put("maxAgeDays", e.max_age_days)
                        .put("timestamp", e.timestamp)
                        .done(),
                    _ => Value::Null,
                };
                events.borrow_mut().push(list(vec![name.into(), value]));
                Handled::Done(Ok(()))
            });
            bus.on(name, &listener);
        }
    }

    fn barrier(&self, mode: String) {
        let world = Rc::downgrade(&self.inner);
        self.pipeline()
            .set_settlement_barrier(Rc::new(move |task, options| {
                let Some(world) = world.upgrade() else {
                    return Ok(None);
                };
                world.calls.borrow_mut().push(list(vec![
                    "barrier".into(),
                    mode.as_str().into(),
                    options.label.as_str().into(),
                ]));
                match mode.as_str() {
                    "run" => task().map(|()| None),
                    "hold" => {
                        world.held.borrow_mut().push(task);
                        Ok(None)
                    }
                    "refuse" => Ok(Some(false)),
                    "abandon" => (options.on_abandoned)().map(|()| None),
                    _ => Err(AppError::new("barrier broke")),
                }
            }));
    }

    fn put(&self, v: &Value) -> Answer {
        let mut rule: Instinct = instinct(v);
        rule.created_at += self.inner.t0;
        rule.updated_at += self.inner.t0;
        self.inner
            .storage
            .create_instinct(&rule, None)
            .map_err(failed)?;
        Ok(Value::Null)
    }

    pub(super) fn call(&self, step: Value) -> std::pin::Pin<Box<dyn Future<Output = Answer>>> {
        let world = self.clone();
        Box::pin(async move { world.run(step).await })
    }

    async fn run(&self, step: Value) -> Answer {
        let parts = step.as_array().unwrap();
        let op = parts[0].as_str().unwrap().to_string_lossy();
        let a = parts.get(1).map_or(Value::Null, |v| self.resolve(v));
        let b = parts.get(2).map_or(Value::Null, |v| self.resolve(v));
        let t0 = self.inner.t0;
        let word = || {
            a.as_str()
                .map(JsString::to_string_lossy)
                .unwrap_or_default()
        };
        let at = |key: &str| number(&a, key).map(|n| n + t0);
        match op.as_str() {
            "new" => self.create(&a),
            "writer" => {
                let writer = Rc::new(Writer(self.inner.calls.clone()));
                self.pipeline().set_note_writer(Some(writer));
                Ok(Value::Null)
            }
            "barrier" => {
                self.barrier(word());
                Ok(Value::Null)
            }
            "release" => {
                let held: Vec<_> = self.inner.held.borrow_mut().drain(..).collect();
                for task in held {
                    task().map_err(failed)?;
                    // `await task()` on work that returns nothing.
                    sb_rt::yield_now().await;
                }
                Ok(Value::Null)
            }
            "put" => self.put(&a),
            "start" => {
                self.pipeline().start(None);
                Ok(Value::Null)
            }
            "stop" => {
                self.pipeline().stop();
                Ok(Value::Null)
            }
            "advance" => {
                // One timer holds less than 25 days.
                let mut left = a.as_number().unwrap();
                while left > 0.0 {
                    let part = left.min(2_147_000_000.0);
                    sleep(part).await;
                    left -= part;
                }
                Ok(Value::Null)
            }
            "tickEvolution" => {
                self.pipeline().tick_evolution();
                Ok(Value::Null)
            }
            "setProjectPath" => {
                self.pipeline().set_project_path(&word());
                Ok(Value::Null)
            }
            "setPromotionThreshold" => {
                self.pipeline()
                    .set_promotion_threshold(a.as_number().unwrap());
                Ok(Value::Null)
            }
            "shown" => {
                self.pipeline().note_guidance_shown(&GuidanceShown {
                    session_id: must(&a, "sessionId"),
                    task_run_id: string(&a, "taskRunId"),
                    instinct_ids: crate::records::list(&a, "instinctIds"),
                    shown_at: at("shownAt"),
                    exposure_run_id: string(&a, "exposureRunId"),
                });
                Ok(Value::Null)
            }
            "notApplied" => self
                .pipeline()
                .note_guidance_not_applied(&GuidanceNotApplied {
                    session_id: must(&a, "sessionId"),
                    task_run_id: string(&a, "taskRunId"),
                    instinct_id: must(&a, "instinctId"),
                    exposed_at: at("exposedAt"),
                    beta_delta: num(&a, "betaDelta"),
                    exposure_run_id: string(&a, "exposureRunId"),
                })
                .map(|j| j.as_str().into())
                .map_err(failed),
            "applied" => self
                .pipeline()
                .note_guidance_applied(&GuidanceApplied {
                    session_id: must(&a, "sessionId"),
                    task_run_id: string(&a, "taskRunId"),
                    instinct_id: must(&a, "instinctId"),
                    exposed_at: at("exposedAt"),
                    success: flag(&a, "success"),
                    verdict_score: num(&a, "verdictScore"),
                    confidence_before: num(&a, "confidenceBefore"),
                    confidence_after: num(&a, "confidenceAfter"),
                    exposure_run_id: string(&a, "exposureRunId"),
                })
                .map(|j| j.as_str().into())
                .map_err(failed),
            "clearRun" => {
                let verdict = get(&b, "verdict").map(|v| TerminalVerdict {
                    success: flag(v, "success"),
                    verdict_score: number(v, "verdictScore"),
                });
                done(self.pipeline().clear_run_instinct_credits(
                    &word(),
                    verdict,
                    string(&b, "runId").as_deref(),
                ))
            }
            "evict" => {
                let n = self.pipeline().evict_session_pending_resolutions(
                    &word(),
                    b.as_str().map(|s| s.to_string_lossy()).as_deref(),
                );
                Ok((n as f64).into())
            }
            "creditNote" => done(
                self.pipeline()
                    .note_applied_instinct_credit(&tool_result(&a, t0)),
            ),
            "handle" => {
                let pipeline = self.pipeline();
                done(
                    awaited(async move { pipeline.handle_tool_result(tool_result(&a, t0)).await })
                        .await,
                )
            }
            "emit" => {
                let bus = self.inner.bus.borrow().clone().unwrap();
                let event = match word().as_str() {
                    "tool:result" => LearningEvent::ToolResult(tool_result(&b, t0)),
                    _ => LearningEvent::FeedbackReaction(FeedbackReactionEvent {
                        r#type: match must(&b, "type").as_str() {
                            "thumbs_up" => FeedbackReactionType::ThumbsUp,
                            _ => FeedbackReactionType::ThumbsDown,
                        },
                        instinct_ids: crate::records::list(&b, "instinctIds"),
                        user_id: string(&b, "userId"),
                        source: match must(&b, "source").as_str() {
                            "button" => sb_contracts::core::event_bus::FeedbackSource::Button,
                            _ => sb_contracts::core::event_bus::FeedbackSource::Reaction,
                        },
                        channel: String::new(),
                        timestamp: t0,
                        run_id: string(&b, "runId"),
                        requester_user_id: string(&b, "requesterUserId"),
                        warned_rules: get(&b, "warnedRules").and_then(Value::as_array).map(
                            |rules| {
                                rules
                                    .iter()
                                    .map(|r| WarnedRule {
                                        instinct_id: must(r, "instinctId"),
                                        tool_name: must(r, "toolName"),
                                    })
                                    .collect()
                            },
                        ),
                    }),
                };
                bus.emit(&event);
                Ok(Value::Null)
            }
            "fire" => {
                let call = self.call(a.clone());
                let task = start(async move { Rc::new(Value::Object(outcome(call.await))) });
                self.inner.fired.borrow_mut().push(task);
                Ok(Value::Null)
            }
            "settle" => {
                let fired: Vec<_> = self.inner.fired.borrow_mut().drain(..).collect();
                let mut all = Vec::new();
                for task in fired {
                    all.push((*task.await).clone());
                }
                Ok(list(all))
            }
            "toolUse" => done(self.pipeline().observe_tool_use(&ToolUse {
                session_id: must(&a, "sessionId"),
                tool_name: must(&a, "toolName"),
                input: object(&a, "input"),
                output: must_text(&a, "output"),
                success: flag(&a, "success"),
                error_details: get(&a, "errorDetails").map(|e| ErrorDetails {
                    code: string(e, "code"),
                    category: ErrorCategory::from(must(e, "category").as_str()),
                    message: must_text(e, "message"),
                    file: string(e, "file"),
                    line: number(e, "line"),
                    stack_trace: None,
                    suggested_fixes: None,
                    read_from: Object::new(),
                }),
            })),
            "observeCorrection" => {
                let pipeline = self.pipeline();
                done(
                    awaited(async move {
                        pipeline
                            .observe_correction(CorrectionObservation {
                                session_id: must(&a, "sessionId"),
                                tool_name: must(&a, "toolName"),
                                original_input: object(&a, "originalInput"),
                                original_output: must_text(&a, "originalOutput"),
                                correction: must_text(&a, "correction"),
                            })
                            .await
                    })
                    .await,
                )
            }
            "recordCorrection" => {
                let pipeline = self.pipeline();
                done(
                    awaited(async move {
                        pipeline
                            .record_correction(CorrectionRecord {
                                original: must_text(&a, "original"),
                                corrected: must_text(&a, "corrected"),
                                source: source(&must(&a, "source")),
                                user_id: string(&a, "userId"),
                                instinct_ids: None,
                            })
                            .await
                    })
                    .await,
                )
            }
            "teach" => self
                .pipeline()
                .teach_explicit(
                    &a.as_str().cloned().unwrap_or_default(),
                    must(&b, "scope").as_str().into(),
                    string(&b, "user").as_deref(),
                )
                .map(|id| id.as_str().into())
                .map_err(failed),
            "trajectory" => done(
                self.pipeline().record_trajectory(TrajectoryRecord {
                    session_id: must(&a, "sessionId"),
                    chat_id: string(&a, "chatId"),
                    task_run_id: string(&a, "taskRunId"),
                    user_id: string(&a, "userId"),
                    project_id: string(&a, "projectId"),
                    task_description: must_text(&a, "taskDescription"),
                    steps: json_of::trajectory_steps(a.get("steps").unwrap()),
                    outcome: json_of::trajectory_outcome(a.get("outcome").unwrap()),
                    applied_instinct_ids: get(&a, "appliedInstinctIds")
                        .map(|_| crate::records::list(&a, "appliedInstinctIds")),
                }),
            ),
            "verdict" => done(self.pipeline().submit_verdict(VerdictSubmission {
                trajectory_id: must(&a, "trajectoryId"),
                judge_type: must(&a, "judgeType").as_str().into(),
                score: num(&a, "score"),
                dimensions: dimensions(&a),
                feedback: text(&a, "feedback"),
            })),
            "trust" => trust(
                self.pipeline()
                    .record_human_trust_signal(&TrustSignalParams {
                        instinct_id: must(&a, "instinctId"),
                        user_id: string(&a, "userId"),
                        requester_user_id: string(&a, "requesterUserId"),
                        run_id: string(&a, "runId"),
                        approval: must(&a, "signal") == "approval",
                    }),
            ),
            "warning" => trust(self.pipeline().record_warning_verdict(&WarningVerdict {
                instinct_id: must(&a, "instinctId"),
                tool_name: must(&a, "toolName"),
                user_id: string(&a, "userId"),
                requester_user_id: string(&a, "requesterUserId"),
                run_id: string(&a, "runId"),
                accepted: flag(&a, "accepted"),
            })),
            "evidence" => done(
                self.pipeline()
                    .record_instinct_outcome_evidence(&word(), b.as_bool().unwrap()),
            ),
            "status" => {
                let Some(mut rule) = self.inner.storage.get_instinct(&word()).map_err(failed)?
                else {
                    return Ok(Value::Null);
                };
                rule.confidence = number(&b, "confidence").unwrap_or(rule.confidence);
                rule.bayesian_alpha = number(&b, "bayesianAlpha").or(rule.bayesian_alpha);
                rule.bayesian_beta = number(&b, "bayesianBeta").or(rule.bayesian_beta);
                rule.cooling_started_at = number(&b, "coolingStartedAt")
                    .map_or(rule.cooling_started_at, |n| {
                        Some(n - super::RECORDED_T0 + t0)
                    });
                rule.cooling_failures = number(&b, "coolingFailures").or(rule.cooling_failures);
                done(self.pipeline().update_instinct_status(&rule))
            }
            "consider" => {
                let mut considered = ConsiderInstinct::new(
                    must(&a, "type").as_str().into(),
                    must_text(&a, "triggerPattern"),
                    must_text(&a, "action"),
                );
                considered.tool_name = string(&a, "toolName");
                considered.scope_type = string(&a, "scopeType").map(|s| s.as_str().into());
                considered.user_id = string(&a, "userId");
                considered.confidence = number(&a, "confidence");
                considered.context_conditions =
                    get(&a, "contextConditions").map(|_| conditions(&a));
                let pipeline = self.pipeline();
                awaited(async move { pipeline.consider_instinct_creation(considered).await })
                    .await
                    .map(|made| made.as_ref().map_or(Value::Null, instinct_value))
                    .map_err(failed)
            }
            "create" => self
                .pipeline()
                .create_instinct(NewInstinct {
                    name: must_text(&a, "name"),
                    r#type: must(&a, "type").as_str().into(),
                    status: must(&a, "status").as_str().into(),
                    confidence: num(&a, "confidence"),
                    trigger_pattern: must_text(&a, "triggerPattern"),
                    action: must_text(&a, "action"),
                    context_conditions: conditions(&a),
                    scope_type: string(&a, "scopeType").map(|s| s.as_str().into()),
                    user_id: string(&a, "userId"),
                })
                .map(|made| instinct_value(&made))
                .map_err(failed),
            "detect" => {
                let pipeline = self.pipeline();
                awaited(async move { pipeline.run_detection_batch().await })
                    .await
                    .map(|run| {
                        Shape::new()
                            .put("instinctsCreated", run.instincts_created)
                            .put("patternsDetected", run.patterns_detected)
                            .done()
                    })
                    .map_err(failed)
            }
            "evolve" => self
                .pipeline()
                .run_evolution()
                .map(|run| {
                    Shape::new()
                        .put("proposals", run.proposals)
                        .put("artifacts", run.artifacts)
                        .done()
                })
                .map_err(failed),
            "materialize" => {
                let rule = self.inner.storage.get_instinct(&word()).map_err(failed)?;
                self.pipeline()
                    .materialize_runtime_artifact(&rule.unwrap())
                    .map(|m| {
                        Shape::new()
                            .put("artifact", crate::records::artifact_value(&m.artifact))
                            .put("proposalCreated", m.proposal_created)
                            .put("created", m.created)
                            .done()
                    })
                    .map_err(failed)
            }
            "prune" => match word().as_str() {
                "history" => {
                    let p = self.pipeline().prune_history();
                    Ok(Shape::new()
                        .put("credits", p.credits)
                        .put("interventions", p.interventions)
                        .put("trajectories", p.trajectories)
                        .put("sessionHits", p.session_hits)
                        .put("trustSignals", p.trust_signals)
                        .put("responseAttributions", p.response_attributions)
                        .done())
                }
                "exposures" => {
                    let p = self.pipeline().prune_exposures();
                    Ok(Shape::new()
                        .put("deleted", p.deleted)
                        .put("olderThanMs", p.older_than_ms)
                        .put("retentionDays", p.retention_days)
                        .done())
                }
                _ => self
                    .pipeline()
                    .prune_observations()
                    .map(|p| {
                        Shape::new()
                            .put("deleted", p.deleted)
                            .put("olderThanMs", p.older_than_ms)
                            .put("retentionDays", p.retention_days)
                            .done()
                    })
                    .map_err(failed),
            },
            "stats" => {
                let s = self.pipeline().get_stats().map_err(failed)?;
                let stats = Shape::new()
                    .put("instinctCount", s.instinct_count)
                    .put("activeInstinctCount", s.active_instinct_count)
                    .put("trajectoryCount", s.trajectory_count)
                    .put("errorPatternCount", s.error_pattern_count)
                    .put("observationCount", s.observation_count)
                    .put(
                        "unprocessedObservationCount",
                        s.unprocessed_observation_count,
                    )
                    .put("runtimeArtifactCount", s.runtime_artifact_count)
                    .put(
                        "activeRuntimeArtifactCount",
                        s.active_runtime_artifact_count,
                    )
                    .done();
                let credit = self.pipeline().is_trajectory_level_credit_enabled();
                Ok(list(vec![stats, credit.into()]))
            }
            "flush" => done(self.inner.storage.flush()),
            "before" => {
                let offer = self
                    .hooks()
                    .on_before_error_analysis(&error_context(&a, t0))
                    .map_err(failed)?;
                self.inner.correlation.replace(offer.correlation_id.clone());
                self.inner
                    .correlations
                    .borrow_mut()
                    .push(offer.correlation_id.clone());
                Ok(Shape::new()
                    .put(
                        "suggestions",
                        list(offer.suggestions.iter().map(match_value).collect()),
                    )
                    .put("recoveryInjection", Value::String(offer.recovery_injection))
                    .put("correlationId", offer.correlation_id.as_str())
                    .done())
            }
            "after" => {
                let hooks = self.hooks();
                done(
                    awaited(
                        async move { hooks.on_after_error_resolution(resolution(&a, t0)).await },
                    )
                    .await,
                )
            }
            "reinforce" => self
                .hooks()
                .reinforce_instinct(
                    &word(),
                    &sb_learning::learning::hooks::error_learning_hooks::Reinforcement {
                        error_context: error_context(b.get("errorContext").unwrap(), t0),
                        success: flag(&b, "success"),
                        verdict_score: number(&b, "verdictScore"),
                    },
                )
                .map(|moved| {
                    moved.map_or(Value::Null, |m| {
                        Shape::new()
                            .put("confidenceBefore", m.confidence_before)
                            .put("confidenceAfter", m.confidence_after)
                            .done()
                    })
                })
                .map_err(failed),
            "penalize" => done(self.hooks().penalize_instinct(
                &word(),
                &sb_learning::learning::hooks::error_learning_hooks::FailedApplication {
                    error_context: error_context(b.get("errorContext").unwrap(), t0),
                    reason: must_text(&b, "reason"),
                },
            )),
            "discard" => {
                self.hooks().discard_exposure(&word());
                Ok(Value::Null)
            }
            "enable" => {
                self.hooks().enable();
                Ok(Value::Null)
            }
            "repair" => {
                let (x, y) = (repair_target(&a), repair_target(&b));
                let is = is_repair_of(x.as_ref(), y.as_ref());
                Ok(list(vec![target(&x), target(&y), is.into()]))
            }
            "unverified" => {
                Ok(is_unverified_repair_action(&a.as_str().cloned().unwrap_or_default()).into())
            }
            "bar" => Ok(reachable_auto_evolve_bar(
                &bayesian(&a),
                &ConfidenceScorer::new(ConfidenceScorerConfig::default()),
            )
            .into()),
            other => Box::pin(self.extra(other, &a, &b)).await,
        }
    }
}
