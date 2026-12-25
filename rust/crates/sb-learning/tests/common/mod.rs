//! Makes the recorded calls on the port.

mod records;

use std::cell::RefCell;
use std::path::Path;

use records::{Shape, boolean, get, list, number, string, text};
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::traits::TrajectoryStore;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_learning::learning::project_scope::{
    create_project_scope_fingerprint, project_scope_matches,
};
use sb_learning::learning::storage::learning_storage::*;
use sb_learning::learning::storage::migrations::MigrationRunner;
use sb_learning::learning::storage::migrations::cross_session_provenance_001::migration_001_cross_session_provenance;
use sb_replay::{Case, Outcome, TempDir};
use sb_sqlite::Db;

/// What the clock reads when a case starts, as the recorder sets it.
const T0: f64 = 2_000_000_000_000.0;

pub fn fingerprint(input: &Value) -> Outcome {
    let path = input.as_array().unwrap()[0]
        .as_str()
        .map(JsString::to_string_lossy);
    Outcome::Ok(
        create_project_scope_fingerprint(path.as_deref()).map_or(Value::Null, Value::String),
    )
}

pub fn matches(input: &Value) -> Outcome {
    let args = input.as_array().unwrap();
    Outcome::Ok(Value::Bool(project_scope_matches(
        args[0].as_str(),
        args[1].as_str(),
    )))
}

// ─── What differs by design ──────────────────────────────────────────────────

/// The tables of the original that nothing reads and the port does not make.
fn left_out(name: &str) -> bool {
    [
        "solutions",
        "evolution_proposals",
        "error_patterns_fts",
        "idx_solutions_pattern",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
}

/// A dump without the left-out objects, and the factor columns' values aside.
fn without_left_out(dump: &Value) -> Value {
    let mut out = dump.as_object().cloned().unwrap_or_default();
    let master: Vec<Value> = dump
        .get("master")
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .filter(|entry| {
            let is = |key| {
                entry
                    .get(key)
                    .and_then(Value::as_str)
                    .map(JsString::to_string_lossy)
                    .unwrap_or_default()
            };
            !left_out(&is("name"))
                && !left_out(&is("tbl_name"))
                && !is("sql").contains("error_patterns_fts")
        })
        .cloned()
        .collect();
    out.insert("master", Value::Array(master));
    if let Some(tables) = dump.get("tables").and_then(Value::as_object) {
        let kept: Object = tables
            .iter()
            .filter(|(name, _)| !left_out(&name.to_string_lossy()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        out.insert("tables", Value::Object(kept));
    }
    Value::Object(out)
}

/// The factor members, which are not ported.
fn without_factors(value: &Value) -> Value {
    match value {
        Value::Object(o) => Value::Object(
            o.iter()
                .filter(|(k, _)| {
                    let k = k.to_string_lossy();
                    !(k.starts_with("factor") && k.chars().nth(6).is_some_and(char::is_uppercase))
                })
                .map(|(k, v)| (k.clone(), without_factors(v)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(without_factors).collect()),
        other => other.clone(),
    }
}

/// The database that the original itself wrote has every table, and the port changes none.
fn keeps_all(case: &Case) -> bool {
    case.input
        .get("db")
        .and_then(Value::as_str)
        .is_some_and(|db| db.to_string_lossy().ends_with("written.db"))
}

/// The two rebuilds that are folded into the last one (`first.db` and `permanent.db` need them
/// in the original) also leave the indexes of `instincts` behind in the first start; the last
/// rebuild alone loses them until the next start.
fn without_instinct_indexes(dump: &Value) -> Value {
    let mut out = dump.as_object().cloned().unwrap_or_default();
    let master = dump
        .get("master")
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .filter(|entry| {
            !entry
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|n| n.to_string_lossy().starts_with("idx_instincts_"))
        })
        .cloned()
        .collect();
    out.insert("master", Value::Array(master));
    Value::Object(out)
}

/// The folded rebuild of `permanent.db` also turned a NULL `bayesian_alpha` into 1 before the
/// first start derived it from the stats; the last rebuild turns it into 1 after that, and the
/// next start derives it. The rows of that one dump are left out; the dumps after the second
/// start are compared whole.
fn without_instinct_rows(dump: &Value) -> Value {
    let mut out = dump.as_object().cloned().unwrap_or_default();
    let mut tables = dump
        .get("tables")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(Value::Object(table)) = tables.get("instincts") {
        let mut table = table.clone();
        table.insert("rows", Value::Array(Vec::new()));
        tables.insert("instincts", Value::Object(table));
    }
    out.insert("tables", Value::Object(tables));
    Value::Object(out)
}

fn rebuilt_early(case: &Case) -> bool {
    case.input
        .get("db")
        .and_then(Value::as_str)
        .is_some_and(|db| {
            let db = db.to_string_lossy();
            db.ends_with("first.db") || db.ends_with("permanent.db")
        })
}

/// Takes what is not ported out of an expectation.
pub fn expected(case: &mut Case) {
    if case.op != "steps" {
        return;
    }
    let keep = keeps_all(case);
    let steps = case
        .input
        .get("steps")
        .and_then(Value::as_array)
        .unwrap_or_default()
        .to_vec();
    let Outcome::Ok(Value::Array(results)) = &case.expect else {
        return;
    };
    let early = rebuilt_early(case);
    let permanent = case
        .input
        .get("db")
        .and_then(Value::as_str)
        .is_some_and(|db| db.to_string_lossy().ends_with("permanent.db"));
    let results = results
        .iter()
        .zip(steps)
        .enumerate()
        .map(|(i, (result, step))| {
            let op = step.as_array().and_then(|s| s[0].as_str()).cloned();
            match op.map(|op| op.to_string_lossy()).as_deref() {
                Some("dump") if !keep => match (result.as_object(), result.get("ok")) {
                    (Some(o), Some(dump)) => {
                        let mut o = o.clone();
                        let mut dump = without_left_out(dump);
                        // The dump right after the first start.
                        if early && i == 1 {
                            dump = without_instinct_indexes(&dump);
                        }
                        if permanent && i == 1 {
                            dump = without_instinct_rows(&dump);
                        }
                        o.insert("ok", dump);
                        Value::Object(o)
                    }
                    _ => result.clone(),
                },
                Some("dump") => result.clone(),
                _ => without_factors(result),
            }
        })
        .collect();
    case.expect = Outcome::Ok(Value::Array(results));
}

// ─── The calls ───────────────────────────────────────────────────────────────

struct Events(RefCell<Vec<Value>>);

impl sb_rt::Emit<LearningEvent> for Events {
    fn emit(&self, event: &LearningEvent) {
        let LearningEvent::InstinctAgeExpired(e) = event else {
            panic!("another event");
        };
        let payload = Shape::new()
            .put("instinctId", e.instinct_id.as_str())
            .put("ageDays", e.age_days)
            .put("maxAgeDays", e.max_age_days)
            .put("timestamp", e.timestamp)
            .done();
        self.0
            .borrow_mut()
            .push(Value::Array(vec!["instinct:age_expired".into(), payload]));
    }
}

struct World {
    db: Db,
    root: TempDir,
    storage: LearningStorage,
    /// The dumps leave out the objects that are not ported.
    keep_all: bool,
}

type R<T> = std::result::Result<T, LearningStorageError>;

type Answer = std::result::Result<Value, (String, String)>;

fn failed(e: LearningStorageError) -> (String, String) {
    let e: sb_contracts::AppError = e.into();
    (e.name.to_string(), e.message.to_string())
}

fn nothing<E>(r: std::result::Result<(), E>) -> std::result::Result<Value, E> {
    r.map(|()| Value::Null)
}

fn many<T>(items: Vec<T>, value: impl Fn(&T) -> Value) -> Value {
    Value::Array(items.iter().map(value).collect())
}

fn maybe<T>(item: Option<T>, value: impl Fn(&T) -> Value) -> Value {
    item.map_or(Value::Null, |item| value(&item))
}

impl World {
    fn storage_at(db: &Db, root: &TempDir) -> LearningStorage {
        LearningStorage::with_strada_home(db.clone(), root.join("learning.db"), root.join("home"))
    }

    fn handle(&self) -> (Db, sb_sqlite::Handle) {
        self.storage.get_database().expect("an open database")
    }

    /// The raw `sql` step, on the storage's own connection.
    fn sql(&self, sql: String, params: Vec<Value>) -> Answer {
        let (db, handle) = self.handle();
        let reader = sql.starts_with("SELECT");
        db.with(&handle, move |c| {
            if reader {
                sb_sqlite::all(c, &sql, &params)
                    .map(|rows| Value::Array(rows.into_iter().map(Value::Object).collect()))
            } else {
                sb_sqlite::run(c, &sql, &params).map(|_| Value::Null)
            }
        })
        .map_err(|e| (e.name().to_string(), e.message().to_string()))
    }

    fn dump(&self) -> Value {
        let (db, handle) = self.handle();
        let dump = sb_replay::schema::dump(|sql| {
            let sql = sql.to_owned();
            db.with(&handle, move |c| sb_sqlite::all(c, &sql, &[]))
                .map(|rows| rows.into_iter().map(Value::Object).collect())
        })
        .unwrap();
        if self.keep_all {
            dump
        } else {
            without_left_out(&dump)
        }
    }

    fn backups(&self) -> Value {
        let names = sb_js::dir::read_dir_sorted(self.root.path()).unwrap();
        Value::Array(
            names
                .iter()
                .filter(|e| e.name.starts_with("learning.db.bak-"))
                .map(|e| e.name.as_str().into())
                .collect(),
        )
    }

    async fn step(&mut self, op: &str, args: &[Value]) -> Answer {
        let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
        let word = |i: usize| {
            arg(i)
                .as_str()
                .map(JsString::to_string_lossy)
                .unwrap_or_default()
        };
        let opt_word = |i: usize| arg(i).as_str().map(JsString::to_string_lossy);
        let num = |i: usize| arg(i).as_number();
        let n = |i: usize| num(i).unwrap_or(f64::NAN);
        let words = |i: usize| sb_learning::learning::storage::json_records::strings(Some(&arg(i)));
        let s = &self.storage;
        let ok = |v: R<Value>| v.map_err(failed);
        use records::*;
        let number_of = |r: R<f64>| ok(r.map(Value::Number));
        match op {
            "tick" => {
                let mut left = n(0);
                while left > 0.0 {
                    let part = left.min(1e9);
                    sb_rt::sleep(part).await;
                    left -= part;
                }
                Ok(Value::Null)
            }
            "initialize" => ok(nothing(s.initialize())),
            "close" => ok(nothing(s.close())),
            "reopen" => {
                s.close().map_err(failed)?;
                self.storage = World::storage_at(&self.db, &self.root);
                ok(nothing(self.storage.initialize()))
            }
            "dump" => Ok(self.dump()),
            "sql" => self.sql(word(0), arg(1).as_array().unwrap_or_default().to_vec()),
            "migrate" => {
                let (db, handle) = self.handle();
                MigrationRunner::new(db, handle, self.root.join("learning.db"))
                    .run(vec![migration_001_cross_session_provenance()])
                    .map(|r| {
                        Shape::new()
                            .put("applied", many(r.applied, |s| s.as_str().into()))
                            .put("skipped", many(r.skipped, |s| s.as_str().into()))
                            .done()
                    })
                    .map_err(|e| (e.name().to_string(), e.message().to_string()))
            }
            "backups" => Ok(self.backups()),
            // The original gives a connection or null; here only whether there is one is seen.
            "getDatabase" => Ok(s.get_database().map_or(Value::Null, |_| true.into())),
            "flush" => ok(nothing(s.flush())),
            "createInstinct" => ok(nothing(
                s.create_instinct(&instinct(&arg(0)), opt_word(1).as_deref()),
            )),
            "getInstinct" => ok(s.get_instinct(&word(0)).map(|i| maybe(i, instinct_value))),
            "updateInstinct" => ok(nothing(s.update_instinct(&instinct(&arg(0))))),
            "updateInstinctFromStore" => {
                ok(nothing(s.get_instinct(&word(0)).and_then(|i| {
                    s.update_instinct(&i.expect("a stored instinct"))
                })))
            }
            "getInstincts" => {
                let o = arg(0);
                let filter = InstinctFilter {
                    status: string(&o, "status").map(|t| t.as_str().into()),
                    r#type: string(&o, "type").map(|t| t.as_str().into()),
                    min_confidence: number(&o, "minConfidence"),
                    visible_to: get(&o, "visibleTo").map(|v| Visibility {
                        user_id: string(v, "userId"),
                    }),
                    with_embedding: boolean(&o, "withEmbedding"),
                };
                ok(s.get_instincts(&filter).map(|v| many(v, instinct_value)))
            }
            "touchInstinct" => ok(nothing(s.touch_instinct(&word(0), num(1)))),
            "updateInstinctEmbedding" => ok(nothing(s.update_instinct_embedding(
                &word(0),
                &sb_learning::learning::storage::json_records::numbers(&arg(1)),
            ))),
            "countInstincts" => number_of(s.count_instincts()),
            "getInstinctByPattern" => ok(s
                .get_instinct_by_pattern(
                    &arg(0).as_str().cloned().unwrap_or_default(),
                    opt_word(1).as_deref(),
                )
                .map(|i| maybe(i, instinct_value))),
            "deleteLowestConfidenceInstincts" => ok(nothing(s.delete_lowest_confidence_instincts(
                &word(0),
                n(1),
                opt_word(2).as_deref(),
            ))),
            "scoped" => {
                let o = arg(0);
                let events = Events(RefCell::default());
                let filter = match string(&o, "scopeFilter").unwrap().as_str() {
                    "project-only" => sb_contracts::learning::types::ScopeFilterMode::ProjectOnly,
                    "project+universal" => {
                        sb_contracts::learning::types::ScopeFilterMode::ProjectAndUniversal
                    }
                    _ => sb_contracts::learning::types::ScopeFilterMode::All,
                };
                let mut query = ScopeQuery::new(string(&o, "projectPath").unwrap(), filter);
                query.max_age_days = number(&o, "maxAgeDays");
                query.status = get(&o, "status").map(|_| {
                    list(&o, "status")
                        .iter()
                        .map(|t| t.as_str().into())
                        .collect()
                });
                query.min_confidence = number(&o, "minConfidence");
                query.user_id = string(&o, "userId");
                query.with_embedding = boolean(&o, "withEmbedding");
                query.event_bus = Some(&events);
                let found = s.get_instincts_for_scope(&query).map_err(failed)?;
                Ok(Shape::new()
                    .put("found", many(found, instinct_value))
                    .put("events", Value::Array(events.0.take()))
                    .done())
            }
            "mergeInstincts" => ok(nothing(s.merge_instincts(&word(0), &word(1)))),
            "instinctEvidenceCounts" => {
                ok(s.instinct_evidence_counts(&words(0)).map(Value::Object))
            }
            "retireInstinct" => {
                let o = arg(1);
                let options = RetireOptions {
                    reason: text(&o, "reason").unwrap_or_default(),
                    actor: text(&o, "actor").unwrap_or_default(),
                    quarantine: boolean(&o, "quarantine"),
                    now: number(&o, "now"),
                };
                ok(s.retire_instinct(&word(0), &options).map(|r| {
                    Shape::new()
                        .put("ok", r.ok)
                        .put("detail", r.detail.as_str())
                        .maybe("from", r.from.as_ref().map(|t| t.as_str()))
                        .maybe("to", r.to.as_ref().map(|t| t.as_str()))
                        .put(
                            "retiredArtifacts",
                            many(r.retired_artifacts, |a| a.as_str().into()),
                        )
                        .done()
                }))
            }
            "addInstinctScope" => ok(nothing(s.add_instinct_scope(&word(0), &word(1)))),
            "addInstinctScopeV2" => ok(nothing(s.add_instinct_scope_v2(
                &word(0),
                &word(1),
                opt_word(2).as_deref(),
                opt_word(3).as_deref(),
            ))),
            "getInstinctScopeCount" => number_of(s.get_instinct_scope_count(&word(0))),
            "incrementCrossSessionHitCount" => ok(nothing(
                s.increment_cross_session_hit_count(&word(0), &word(1)),
            )),
            "getInstinctScopes" => ok(s.get_instinct_scopes(&word(0)).map(|v| {
                many(v, |r| {
                    Shape::new()
                        .put("instinctId", r.instinct_id.as_str())
                        .put("projectPath", r.project_path.as_str())
                        .put(
                            "scopeType",
                            r.scope_type.as_deref().map_or(Value::Null, Value::from),
                        )
                        .put(
                            "userId",
                            r.user_id.as_deref().map_or(Value::Null, Value::from),
                        )
                        .put("createdAt", r.created_at)
                        .done()
                })
            })),
            "createTrajectory" => ok(nothing(s.create_trajectory(trajectory(&arg(0))))),
            "getTrajectory" => ok(s
                .get_trajectory(&word(0))
                .map(|t| maybe(t, trajectory_value))),
            "getTrajectoryByTaskRun" => ok(s
                .get_trajectory_by_task_run(&word(0), opt_word(1).as_deref())
                .map(|t| maybe(t, trajectory_value))),
            "getTrajectories" => {
                let o = arg(0);
                let options = TrajectoryQuery {
                    since: number(&o, "since"),
                    limit: number(&o, "limit"),
                };
                // Through the trait, as the lower crates call it.
                TrajectoryStore::get_trajectories(s, options)
                    .map(|v| many(v, trajectory_value))
                    .map_err(|e| (e.name.to_string(), e.message.to_string()))
            }
            "getReplayTrajectoriesForOwner" => {
                let o = arg(0);
                let query = ReplayQuery {
                    user_id: string(&o, "userId").unwrap_or_default(),
                    project_id: string(&o, "projectId"),
                    limit: number(&o, "limit").unwrap_or(f64::NAN),
                };
                ok(s.get_replay_trajectories_for_owner(&query)
                    .map(|v| many(v, candidate_value)))
            }
            "recordVerdict" => ok(nothing(s.record_verdict(&verdict(&arg(0))))),
            "getLatestTrajectoryVerdictScores" => {
                TrajectoryStore::get_latest_trajectory_verdict_scores(s, words(0))
                    .map(|v| {
                        many(v, |(id, score)| {
                            Value::Array(vec![
                                id.as_str().into(),
                                Shape::new()
                                    .put("score", score.score)
                                    .put("createdAt", score.created_at)
                                    .done(),
                            ])
                        })
                    })
                    .map_err(|e| (e.name.to_string(), e.message.to_string()))
            }
            "getUnprocessedTrajectories" => ok(s
                .get_unprocessed_trajectories(num(0))
                .map(|v| many(v, trajectory_value))),
            "markTrajectoriesProcessed" => ok(nothing(s.mark_trajectories_processed(&words(0)))),
            "pruneProcessedTrajectories" => number_of(s.prune_processed_trajectories(n(0))),
            "recordObservation" => ok(nothing(s.record_observation(observation(&arg(0))))),
            "getUnprocessedObservations" => ok(s
                .get_unprocessed_observations(num(0))
                .map(|v| many(v, observation_value))),
            "markObservationsProcessed" => ok(nothing(s.mark_observations_processed(&words(0)))),
            "pruneProcessedObservations" => number_of(s.prune_processed_observations(n(0))),
            "upsertErrorPattern" => ok(nothing(s.upsert_error_pattern(&error_pattern(&arg(0))))),
            "upsertRuntimeArtifact" => ok(nothing(s.upsert_runtime_artifact(&artifact(&arg(0))))),
            "getRuntimeArtifact" => ok(s
                .get_runtime_artifact(&word(0))
                .map(|a| maybe(a, artifact_value))),
            "getRuntimeArtifacts" => {
                let o = arg(0);
                let filter = ArtifactFilter {
                    states: get(&o, "states").map(|_| {
                        list(&o, "states")
                            .iter()
                            .map(|t| t.as_str().into())
                            .collect()
                    }),
                    kinds: get(&o, "kinds").map(|_| {
                        list(&o, "kinds")
                            .iter()
                            .map(|t| t.as_str().into())
                            .collect()
                    }),
                    limit: number(&o, "limit"),
                    visibility: get(&o, "visibility").map(|v| ArtifactVisibility {
                        user_id: string(v, "userId"),
                    }),
                };
                ok(s.get_runtime_artifacts(&filter)
                    .map(|v| many(v, artifact_value)))
            }
            "getRuntimeArtifactBySourceInstinct" => {
                let kind = opt_word(1).map(|k| k.as_str().into());
                let states: Option<Vec<_>> = arg(2)
                    .as_array()
                    .map(|_| words(2).iter().map(|t| t.as_str().into()).collect());
                ok(s.get_runtime_artifact_by_source_instinct(
                    &word(0),
                    kind.as_ref(),
                    states.as_deref(),
                )
                .map(|a| maybe(a, artifact_value)))
            }
            "getRuntimeArtifactsBySourceInstinct" => ok(s
                .get_runtime_artifacts_by_source_instinct(&word(0))
                .map(|v| many(v, artifact_value))),
            _ => self.ledger_step(op, args),
        }
    }

    fn ledger_step(&mut self, op: &str, args: &[Value]) -> Answer {
        let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
        let word = |i: usize| {
            arg(i)
                .as_str()
                .map(JsString::to_string_lossy)
                .unwrap_or_default()
        };
        let opt_word = |i: usize| arg(i).as_str().map(JsString::to_string_lossy);
        let num = |i: usize| arg(i).as_number();
        let n = |i: usize| num(i).unwrap_or(f64::NAN);
        let s = &self.storage;
        let ok = |v: R<Value>| v.map_err(failed);
        let number_of = |r: R<f64>| ok(r.map(Value::Number));
        let o = arg(0);
        let must = |key| string(&o, key).unwrap_or_default();
        let amount = |key| number(&o, key).unwrap_or(f64::NAN);
        let or_null = |t: Option<String>| t.map_or(Value::Null, |t| t.as_str().into());
        match op {
            "writeLifecycleLog" => ok(nothing(s.write_lifecycle_log(&LifecycleEntry {
                instinct_id: must("instinctId"),
                from_status: must("fromStatus").as_str().into(),
                to_status: must("toStatus").as_str().into(),
                reason: text(&o, "reason").unwrap_or_default(),
                confidence_at_transition: amount("confidenceAtTransition"),
                bayesian_alpha: amount("bayesianAlpha"),
                bayesian_beta: amount("bayesianBeta"),
                observation_count: amount("observationCount"),
                timestamp: amount("timestamp"),
            }))),
            "getLifecycleLogs" => {
                let filter = LifecycleFilter {
                    instinct_id: string(&o, "instinctId"),
                    since: number(&o, "since"),
                    limit: number(&o, "limit"),
                };
                ok(s.get_lifecycle_logs(&filter).map(|v| {
                    many(v, |e| {
                        Shape::new()
                            .put("instinctId", e.instinct_id.as_str())
                            .put("fromStatus", e.from_status.as_str())
                            .put("toStatus", e.to_status.as_str())
                            .put("reason", Value::String(e.reason.clone()))
                            .put("confidenceAtTransition", e.confidence_at_transition)
                            .put("bayesianAlpha", e.bayesian_alpha)
                            .put("bayesianBeta", e.bayesian_beta)
                            .put("observationCount", e.observation_count)
                            .put("timestamp", e.timestamp)
                            .done()
                    })
                }))
            }
            "recordInstinctCredit" => {
                ok(nothing(s.record_instinct_credit(&InstinctCreditRecord {
                    instinct_id: must("instinctId"),
                    session_id: must("sessionId"),
                    task_run_id: string(&o, "taskRunId"),
                    success: boolean(&o, "success").unwrap_or_default(),
                    verdict_score: amount("verdictScore"),
                    source: if must("source") == "terminal" {
                        CreditSource::Terminal
                    } else {
                        CreditSource::Observed
                    },
                    confidence_before: amount("confidenceBefore"),
                    confidence_after: amount("confidenceAfter"),
                    status_at: must("statusAt"),
                    timestamp: amount("timestamp"),
                    exposed_at: number(&o, "exposedAt"),
                    applied: boolean(&o, "applied").unwrap_or(true),
                })))
            }
            "getInstinctCredits" => {
                let filter = CreditFilter {
                    instinct_id: string(&o, "instinctId"),
                    task_run_id: string(&o, "taskRunId"),
                    since: number(&o, "since"),
                    limit: number(&o, "limit"),
                };
                ok(s.get_instinct_credits(&filter).map(|v| {
                    many(v, |c| {
                        Shape::new()
                            .put("instinctId", c.instinct_id.as_str())
                            .put("sessionId", c.session_id.as_str())
                            .maybe("taskRunId", c.task_run_id.as_deref())
                            .put("success", c.success)
                            .put("verdictScore", c.verdict_score)
                            .put("source", c.source.as_str())
                            .put("confidenceBefore", c.confidence_before)
                            .put("confidenceAfter", c.confidence_after)
                            .put("statusAt", c.status_at.as_str())
                            .put("timestamp", c.timestamp)
                            .maybe("exposedAt", c.exposed_at)
                            .put("applied", c.applied)
                            .done()
                    })
                }))
            }
            "countInstinctCreditsAcross" => {
                ok(s.count_instinct_credits_across(&word(0), n(1)).map(|c| {
                    Shape::new()
                        .put("exposedAfter", c.exposed_after)
                        .put("settledAfterExposedBefore", c.settled_after_exposed_before)
                        .put("exposureUnknown", c.exposure_unknown)
                        .done()
                }))
            }
            "pruneInstinctCredits" => number_of(s.prune_instinct_credits(n(0))),
            "recordInstinctExposure" => ok(nothing(s.record_instinct_exposure(&ExposureEntry {
                instinct_id: must("instinctId"),
                session_id: must("sessionId"),
                task_run_id: string(&o, "taskRunId"),
                shown_at: amount("shownAt"),
            }))),
            "markInstinctExposureJudged" => ok(s
                .mark_instinct_exposure_judged(&ExposureJudgement {
                    instinct_id: must("instinctId"),
                    session_id: must("sessionId"),
                    task_run_id: string(&o, "taskRunId"),
                    judged_as: if must("judgedAs") == "credited" {
                        JudgedAs::Credited
                    } else {
                        JudgedAs::NotApplied
                    },
                    judged_at: number(&o, "judgedAt"),
                })
                .map(Value::Bool)),
            "getExposureCoverage" => {
                let filter = ExposureFilter {
                    since: number(&o, "since"),
                    until: number(&o, "until"),
                    instinct_id: string(&o, "instinctId"),
                };
                ok(s.get_exposure_coverage(&filter).map(|v| {
                    many(v, |c| {
                        Shape::new()
                            .put("instinctId", c.instinct_id.as_str())
                            .put("shown", c.shown)
                            .put("judged", c.judged)
                            .put("firstShownAt", c.first_shown_at)
                            .put("lastShownAt", c.last_shown_at)
                            .done()
                    })
                }))
            }
            "pruneInstinctExposures" => number_of(s.prune_instinct_exposures(n(0))),
            "pruneInterventionLog" => number_of(s.prune_intervention_log(n(0))),
            "pruneTrustSignals" => number_of(s.prune_trust_signals(n(0))),
            "pruneSessionHitMarkers" => number_of(s.prune_session_hit_markers(n(0))),
            "recordTrustSignal" => ok(s
                .record_trust_signal(&TrustSignalEntry {
                    instinct_id: must("instinctId"),
                    user_id: must("userId"),
                    run_key: must("runKey"),
                    signal: if must("signal") == "approval" {
                        TrustSignal::Approval
                    } else {
                        TrustSignal::Rejection
                    },
                    created_at: amount("createdAt"),
                    keep: amount("keep"),
                })
                .map(Value::Bool)),
            "getTrustSignals" => ok(s
                .get_trust_signals(&word(0), n(1))
                .map(|v| many(v, |t| t.as_str().into()))),
            "updateInstinctTrustLevel" => ok(nothing(
                s.update_instinct_trust_level(&word(0), &word(1).as_str().into()),
            )),
            "recordResponseAttribution" => {
                let warned = get(&o, "warnedRules")
                    .and_then(Value::as_array)
                    .unwrap_or_default()
                    .iter()
                    .map(|r| WarnedRule {
                        instinct_id: string(r, "instinctId").unwrap_or_default(),
                        tool_name: string(r, "toolName").unwrap_or_default(),
                    })
                    .collect();
                ok(nothing(s.record_response_attribution(
                    &ResponseAttributionRow {
                        channel: must("channel"),
                        chat_id: must("chatId"),
                        message_ref: must("messageRef"),
                        run_id: string(&o, "runId"),
                        requester_user_id: string(&o, "requesterUserId"),
                        instinct_ids: list(&o, "instinctIds"),
                        warned_rules: warned,
                        created_at: amount("createdAt"),
                    },
                )))
            }
            "getResponseAttribution" => ok(s
                .get_response_attribution(&word(0), &word(1), opt_word(2).as_deref(), n(3))
                .map(|r| {
                    maybe(r, |r| {
                        Shape::new()
                            .put("channel", r.channel.as_str())
                            .put("chatId", r.chat_id.as_str())
                            .put("messageRef", r.message_ref.as_str())
                            .maybe("runId", r.run_id.as_deref())
                            .maybe("requesterUserId", r.requester_user_id.as_deref())
                            .put(
                                "instinctIds",
                                many(r.instinct_ids.clone(), |i| i.as_str().into()),
                            )
                            .put(
                                "warnedRules",
                                many(r.warned_rules.clone(), |w| {
                                    Shape::new()
                                        .put("instinctId", w.instinct_id.as_str())
                                        .put("toolName", w.tool_name.as_str())
                                        .done()
                                }),
                            )
                            .put("createdAt", r.created_at)
                            .done()
                    })
                })),
            "pruneResponseAttributions" => number_of(s.prune_response_attributions(n(0), n(1))),
            "incrementWeeklyCounter" => {
                let event = match word(0).as_str() {
                    "promoted" => WeeklyEvent::Promoted,
                    "deprecated" => WeeklyEvent::Deprecated,
                    "cooling_started" => WeeklyEvent::CoolingStarted,
                    "cooling_recovered" => WeeklyEvent::CoolingRecovered,
                    // No other value has a type here; the recorded one is a refusal.
                    _ => {
                        return Err((
                            "SqliteError".into(),
                            "CHECK constraint failed: event_type IN ('promoted', 'deprecated', 'cooling_started', 'cooling_recovered')".into(),
                        ));
                    }
                };
                ok(nothing(s.increment_weekly_counter(event)))
            }
            "getWeeklyCounters" => ok(s.get_weekly_counters(num(0)).map(|v| {
                many(v, |c| {
                    Shape::new()
                        .put("weekStart", c.week_start)
                        .put("eventType", c.event_type.as_str())
                        .put("count", c.count)
                        .done()
                })
            })),
            "logIntervention" => ok(nothing(s.log_intervention(&Intervention {
                id: must("id"),
                instinct_id: must("instinctId"),
                tool_name: must("toolName"),
                tier: must("tier"),
                action_taken: text(&o, "actionTaken").unwrap_or_default(),
                user_id: string(&o, "userId"),
                created_at: amount("createdAt"),
            }))),
            "getInterventionLogs" => ok(s
                .get_intervention_logs(opt_word(0).as_deref(), num(1))
                .map(|v| {
                    many(v, |e| {
                        Shape::new()
                            .put("id", e.id.as_str())
                            .put("instinctId", e.instinct_id.as_str())
                            .put("toolName", e.tool_name.as_str())
                            .put("tier", e.tier.as_str())
                            .put("actionTaken", Value::String(e.action_taken.clone()))
                            .put("userId", or_null(e.user_id.clone()))
                            .put("createdAt", e.created_at)
                            .done()
                    })
                })),
            "storeFeedback" => ok(nothing(s.store_feedback(&FeedbackRecord {
                id: must("id"),
                r#type: must("type"),
                user_id: string(&o, "userId"),
                instinct_ids: text(&o, "instinctIds"),
                content: text(&o, "content"),
                scope_type: string(&o, "scopeType"),
                source: string(&o, "source"),
                created_at: amount("createdAt"),
            }))),
            "hasReactionFrom" => ok(s
                .has_reaction_from(&word(0), &word(1), &word(2))
                .map(Value::Bool)),
            "getFeedbackByInstinct" => ok(s.get_feedback_by_instinct(&word(0)).map(|v| {
                many(v, |f| {
                    let text = |t: &Option<JsString>| t.clone().map_or(Value::Null, Value::String);
                    Shape::new()
                        .put("id", f.id.as_str())
                        .put("type", f.r#type.as_str())
                        .put("userId", or_null(f.user_id.clone()))
                        .put("instinctIds", text(&f.instinct_ids))
                        .put("content", text(&f.content))
                        .put("scopeType", or_null(f.scope_type.clone()))
                        .put("source", or_null(f.source.clone()))
                        .put("createdAt", f.created_at)
                        .done()
                })
            })),
            "getStats" => ok(s.get_stats().map(|t| {
                Shape::new()
                    .put("instinctCount", t.instinct_count)
                    .put("activeInstinctCount", t.active_instinct_count)
                    .put("trajectoryCount", t.trajectory_count)
                    .put("errorPatternCount", t.error_pattern_count)
                    .put("observationCount", t.observation_count)
                    .put(
                        "unprocessedObservationCount",
                        t.unprocessed_observation_count,
                    )
                    .put("runtimeArtifactCount", t.runtime_artifact_count)
                    .put(
                        "activeRuntimeArtifactCount",
                        t.active_runtime_artifact_count,
                    )
                    .done()
            })),
            "getHealthAggregates" => ok(s.get_health_aggregates().map(health_value)),
            op => panic!("unknown step {op}"),
        }
    }
}

fn health_value(h: HealthAggregates) -> Value {
    let sum = |n: Option<f64>| n.map_or(Value::Null, Value::Number);
    let i = h.instinct_summary;
    let performers = |v: Vec<InstinctPerformance>| {
        many(v, |p| {
            Shape::new()
                .put("id", p.id.as_str())
                .put("name", Value::String(p.name.clone()))
                .put("confidence", p.confidence)
                .put("status", p.status.as_str())
                .done()
        })
    };
    Shape::new()
        .put(
            "instinctSummary",
            Shape::new()
                .put("total", i.total)
                .put("active", sum(i.active))
                .put("deprecated", sum(i.deprecated))
                .put("permanent", sum(i.permanent))
                .put("proposed", sum(i.proposed))
                .put("avgConfidence", i.avg_confidence)
                .done(),
        )
        .put("topPerformers", performers(h.top_performers))
        .put("lowPerformers", performers(h.low_performers))
        .put(
            "feedbackCounts",
            h.feedback_counts.map_or(Value::Null, |c| {
                Shape::new()
                    .put("thumbs_up", c.thumbs_up)
                    .put("thumbs_down", c.thumbs_down)
                    .put("teaching", c.teaching)
                    .put("correction", c.correction)
                    .done()
            }),
        )
        .put(
            "recentFeedback",
            many(h.recent_feedback, |r| {
                Shape::new()
                    .put("id", r.id.as_str())
                    .put("type", r.r#type.as_str())
                    .put(
                        "content",
                        r.content.clone().map_or(Value::Null, Value::String),
                    )
                    .put("createdAt", r.created_at)
                    .done()
            }),
        )
        .done()
}

/// The warnings logged since `mark`, as the recorder writes them.
fn warnings(mark: &str) -> Vec<Value> {
    let all = sb_log::logger::get_log_ring_buffer();
    let from = all
        .iter()
        .rposition(|e| e.message.to_string_lossy() == mark)
        .map_or(0, |i| i + 1);
    all[from..]
        .iter()
        .filter_map(|entry| {
            let level = format!("{:?}", entry.level).to_lowercase();
            (level == "warn" || level == "error").then(|| {
                Value::Array(vec![
                    level.as_str().into(),
                    Value::String(entry.message.clone()),
                    entry.meta.clone().map_or(Value::Null, Value::Object),
                ])
            })
        })
        .collect()
}

/// `JSON.parse(JSON.stringify(value))`, which the recorder puts every value through.
fn plain(value: &Value) -> Value {
    json::stringify(value)
        .ok()
        .and_then(|text| json::parse(&text).ok())
        .unwrap_or_default()
}

/// The inputs as the original got them: a member that is `undefined` is not there.
fn given(value: &Value) -> Value {
    match value {
        Value::Object(o) => Value::Object(
            o.iter()
                .filter(|(_, v)| v.get("$js").is_none())
                .map(|(k, v)| (k.clone(), given(v)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(given).collect()),
        other => other.clone(),
    }
}

pub fn run_case(folder: &Path, input: &Value) -> Vec<Value> {
    let root = TempDir::new().unwrap();
    let from = input.get("db").and_then(Value::as_str).cloned();
    let permanent = from
        .as_ref()
        .is_some_and(|db| db.to_string_lossy().ends_with("permanent.db"));
    let keep_all = from
        .as_ref()
        .is_some_and(|db| db.to_string_lossy().ends_with("written.db"));
    if let Some(from) = from {
        std::fs::copy(
            folder.join(from.to_string_lossy()),
            root.join("learning.db"),
        )
        .unwrap();
    }
    let steps = given(input.get("steps").unwrap());
    let steps = steps.as_array().unwrap().to_vec();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        // Timers take at most 2^31 ms at a time.
        while sb_rt::date_now() < T0 {
            sb_rt::sleep((T0 - sb_rt::date_now()).min(1e9)).await;
        }
        let db = Db::spawn().unwrap();
        let storage = World::storage_at(&db, &root);
        let mut world = World {
            db,
            root,
            storage,
            keep_all,
        };
        let mut results = Vec::new();
        for (i, step) in steps.iter().enumerate() {
            let step = step.as_array().unwrap();
            let op = step[0].as_str().unwrap().to_string_lossy();
            let mark = format!("--mark {i} {}", world.root.path());
            sb_log::get_logger_safe()
                .debug(mark.as_str(), None)
                .unwrap();
            let mut answer = world.step(&op, &step[1..]).await;
            if permanent && i == 1 {
                answer = answer.map(|dump| without_instinct_rows(&dump));
            }
            let mut result = Object::new();
            match answer {
                Ok(value) => result.insert("ok", plain(&value)),
                Err((name, message)) => {
                    let message = message.replace(&world.root.path(), "$T");
                    let error = Shape::new()
                        .put("name", name.as_str())
                        .put("message", message.as_str())
                        .done();
                    result.insert("err", error)
                }
            };
            let logged = warnings(&mark);
            if !logged.is_empty() {
                result.insert("logs", plain(&Value::Array(logged)));
            }
            results.push(Value::Object(result));
        }
        // A buffer that cannot be written fails here, as in the recorder.
        let _ = world.storage.close();
        results
    })
    .unwrap()
}
