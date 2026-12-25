//! A case's calls, made on one fresh database, as `runCase` in the recorder makes them.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::TaskType;
use sb_contracts::learning::feedback::response_attribution::{ResponseAttribution, WarnedRule};
use sb_contracts::learning::types::{
    CorrectionRecord, FeedbackSource, Instinct, PatternMatch, PatternMatchInput,
    RuntimeArtifactMatch, ScopeFilterMode, TrajectoryOutcome,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_learning::agents::instinct_retriever::{InstinctRetriever, InstinctRetrieverOptions};
use sb_learning::agents::trajectory_replay_retriever::{InsightsParams, TrajectoryReplayRetriever};
use sb_learning::learning::feedback::feedback_handler::{
    FeedbackHandler, FeedbackHandlerOptions, ReactionContext, ReactionParams,
};
use sb_learning::learning::feedback::response_attribution::ResponseAttributionLedger;
use sb_learning::learning::intervention::intervention_engine::InterventionEngine;
use sb_learning::learning::matching::pattern_matcher::{
    EmbedderLike, EmbeddingVector, ErrorMatchOptions, PatternMatcher, PatternMatcherOptions,
    ScopeContext, SimilarOptions,
};
use sb_learning::learning::runtime_artifact_manager::{
    MatchForTaskParams, Materialized, RecentArtifactsOptions, RuntimeArtifactEvaluationInput,
    RuntimeArtifactManager, Verdict,
};
use sb_learning::learning::seeds::framework_seeds::seed_all_framework_conventions;
use sb_learning::learning::storage::json_records as json_of;
use sb_learning::learning::storage::learning_storage::{InstinctFilter, LearningStorage};
use sb_learning::test_hooks;
use sb_records::metrics::metrics_recorder::MetricsRecorder;
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_replay::TempDir;
use sb_sqlite::Db;

use super::{js, js_texts, strings, text, texts};
use crate::records::{Shape, artifact_value, instinct, instinct_value, number, string, trajectory};

const T0: f64 = 2_000_000_000_000.0;

pub fn unopened_storage() -> LearningStorage {
    LearningStorage::new(Db::spawn().unwrap(), "unopened.db")
}

pub fn attribution_value(a: &ResponseAttribution) -> Value {
    Shape::new()
        .put("instinctIds", texts(&a.instinct_ids))
        .put("warnedRules", rules_value(&a.warned_rules))
        .maybe("runId", a.run_id.as_deref())
        .maybe("requesterUserId", a.requester_user_id.as_deref())
        .done()
}

fn rule_value(r: &WarnedRule) -> Value {
    Shape::new()
        .put("instinctId", r.instinct_id.as_str())
        .put("toolName", r.tool_name.as_str())
        .done()
}

fn rules_value(rules: &[WarnedRule]) -> Value {
    Value::Array(rules.iter().map(rule_value).collect())
}

fn rules(value: &Value) -> Vec<WarnedRule> {
    value
        .as_array()
        .unwrap_or_default()
        .iter()
        .map(|r| WarnedRule {
            instinct_id: text(r.get("instinctId").unwrap()),
            tool_name: text(r.get("toolName").unwrap()),
        })
        .collect()
}

fn context_value(c: &ReactionContext) -> Value {
    Shape::new()
        .maybe("runId", c.run_id.as_deref())
        .maybe("requesterUserId", c.requester_user_id.as_deref())
        .maybe("warnedRules", c.warned_rules.as_deref().map(rules_value))
        .done()
}

type Seen = Rc<RefCell<Vec<Value>>>;

struct Events(Seen);

impl sb_rt::Emit<sb_contracts::core::event_bus::LearningEvent> for Events {
    fn emit(&self, event: &sb_contracts::core::event_bus::LearningEvent) {
        use sb_contracts::core::event_bus::LearningEvent as E;
        let (name, payload) = match event {
            E::InstinctAgeExpired(e) => (
                "instinct:age_expired",
                Shape::new()
                    .put("instinctId", e.instinct_id.as_str())
                    .put("ageDays", e.age_days)
                    .put("maxAgeDays", e.max_age_days)
                    .put("timestamp", e.timestamp)
                    .done(),
            ),
            E::InstinctMerged(e) => (
                "instinct:merged",
                Shape::new()
                    .put("winner", instinct_value(&e.winner))
                    .put("loserId", e.loser_id.as_str())
                    .put("reason", Value::String(e.reason.clone()))
                    .put("timestamp", e.timestamp)
                    .done(),
            ),
            _ => panic!("another event"),
        };
        self.0
            .borrow_mut()
            .push(Value::Array(vec![name.into(), payload]));
    }
}

struct Embedder(Seen);

impl EmbedderLike for Embedder {
    fn embed(&self, value: JsString) -> sb_rt::Task<Result<EmbeddingVector, AppError>> {
        let calls = self.0.clone();
        sb_rt::start(async move {
            calls.borrow_mut().push(Value::Array(vec![
                "embed".into(),
                Value::String(value.clone()),
            ]));
            let x = value
                .units()
                .iter()
                .fold(0u32, |x, unit| (x + u32::from(*unit)) % 97);
            if x % 11 == 0 {
                return Err(AppError::new("embedder down"));
            }
            Ok(EmbeddingVector {
                vector: vec![1.0, f64::from(x % 5), f64::from(x % 3)],
                dimensions: 3.0,
            })
        })
    }
}

/// The same, with what the second set of cases also looks at.
fn found_in_full(matches: &[PatternMatch]) -> Value {
    let rows = found(matches);
    let rows = rows.as_array().unwrap().iter().zip(matches);
    Value::Array(
        rows.map(|(row, m)| {
            let mut row = row.as_array().unwrap().to_vec();
            row.push(m.priority.into());
            row.push(texts(&m.matched_fields));
            Value::Array(row)
        })
        .collect(),
    )
}

fn found(matches: &[PatternMatch]) -> Value {
    Value::Array(
        matches
            .iter()
            .map(|m| {
                let id = m
                    .instinct
                    .as_ref()
                    .map(|i| i.id.as_str().to_string())
                    .or_else(|| m.error_pattern.as_ref().map(|p| p.id.as_str().to_string()));
                Value::Array(vec![
                    id.map_or(Value::Null, |id| id.as_str().into()),
                    m.r#type.as_str().into(),
                    m.confidence.into(),
                    m.relevance.into(),
                    Value::String(m.match_reason.clone()),
                ])
            })
            .collect(),
    )
}

fn scope(value: &Value) -> ScopeContext {
    ScopeContext {
        project_path: string(value, "projectPath").unwrap(),
        scope_filter: ScopeFilterMode::parse(&string(value, "scopeFilter").unwrap()).unwrap(),
        user_id: string(value, "userId"),
        max_age_days: number(value, "maxAgeDays"),
        recency_boost: number(value, "recencyBoost").unwrap(),
        scope_boost: number(value, "scopeBoost").unwrap(),
        current_boot_count: number(value, "currentBootCount"),
        current_session_id: string(value, "currentSessionId"),
    }
}

fn similar_options(value: &Value) -> SimilarOptions {
    SimilarOptions {
        min_similarity: number(value, "minSimilarity"),
        max_results: number(value, "maxResults"),
        type_filter: string(value, "typeFilter"),
        scope: value.get("scope").map(scope),
        query_is_request: value.get("queryIsRequest").and_then(Value::as_bool) == Some(true),
        on_candidates: None,
    }
}

fn match_value(m: &RuntimeArtifactMatch) -> Value {
    Shape::new()
        .put("artifact", artifact_value(&m.artifact))
        .put("matchScore", m.match_score)
        .put("taskTypeMatched", m.task_type_matched)
        .put("projectWorldMatched", m.project_world_matched)
        .put("toolCoverage", m.tool_coverage)
        .put("keywordCoverage", m.keyword_coverage)
        .put("requiredToolsSatisfied", m.required_tools_satisfied)
        .put(
            "usableForExecutionGuidance",
            m.usable_for_execution_guidance,
        )
        .done()
}

fn replay_context_value(
    context: Option<sb_contracts::learning::types::TrajectoryReplayContext>,
) -> Value {
    let Some(context) = context else {
        return Value::Null;
    };
    json_of::trajectory_outcome_value(&TrajectoryOutcome {
        success: true,
        final_output: None,
        total_steps: 0.0,
        had_errors: false,
        error_count: 0.0,
        duration_ms: 0.0,
        completion_rate: 0.0,
        replay_context: Some(context),
        read_from: Object::new(),
    })
    .get("replayContext")
    .cloned()
    .unwrap_or(Value::Null)
}

fn renamed_text(value: &str, seen: &mut HashMap<String, usize>) -> String {
    let hex = |c: char| c.is_ascii_digit() || ('a'..='f').contains(&c);
    let mut out = String::new();
    let mut before = ' ';
    let mut rest = value;
    while let Some(c) = rest.chars().next() {
        let run = rest.len() - rest.trim_start_matches(hex).len();
        let uuid = rest.get(..36).filter(|u| {
            u.char_indices().all(|(i, c)| {
                if [8, 13, 18, 23].contains(&i) {
                    c == '-'
                } else {
                    hex(c)
                }
            })
        });
        let plain = (run >= 16
            && !hex(before)
            && before != '.'
            && rest[..run].contains(|c: char| c.is_ascii_alphabetic()))
        .then(|| &rest[..run]);
        let stamped = (run == 8 && after_stamp(&out)).then(|| &rest[..run]);
        if let Some(id) = uuid.or(plain).or(stamped) {
            let next = seen.len();
            let n = *seen.entry(id.to_string()).or_insert(next);
            out.push_str(&format!("#{n}"));
            before = 'f';
            rest = &rest[id.len()..];
        } else {
            out.push(c);
            before = c;
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

/// Whether `text` ends in `_<13 digits>_`, as a time-stamped id does before its drawn part.
fn after_stamp(text: &str) -> bool {
    text.strip_suffix('_')
        .and_then(|t| t.len().checked_sub(14).and_then(|at| t.get(at..)))
        .is_some_and(|tail| tail.starts_with('_') && tail[1..].bytes().all(|b| b.is_ascii_digit()))
}

/// Renames drawn ids by first sight, in the order of the original's members.
fn renamed(value: &Value) -> Value {
    let text = renamed_text(
        &sb_js::json::stringify(value).unwrap_or_default(),
        &mut HashMap::new(),
    );
    sb_js::json::parse(&text).unwrap()
}

struct World {
    /// The second set of cases: matches in full, an error as its message.
    in_full: bool,
    root: TempDir,
    db: Db,
    storage: LearningStorage,
    calls: Seen,
    matcher: PatternMatcher,
    semantic: PatternMatcher,
    engine: InterventionEngine,
    feedback: FeedbackHandler,
    ledger: ResponseAttributionLedger,
    clock: Rc<Cell<f64>>,
    manager: RuntimeArtifactManager,
    trajectories: TrajectoryReplayRetriever,
    retriever: InstinctRetriever,
}

fn hooks(calls: &Seen) -> FeedbackHandlerOptions {
    let (a, b, c) = (calls.clone(), calls.clone(), calls.clone());
    FeedbackHandlerOptions {
        on_reaction: Some(Rc::new(move |it: Instinct, positive: bool| {
            a.borrow_mut().push(Value::Array(vec![
                "onReaction".into(),
                it.id.as_str().into(),
                positive.into(),
            ]));
            Ok(())
        })),
        on_human_signal: Some(Rc::new(
            move |id: &str, user: &str, positive: bool, context: &ReactionContext| {
                b.borrow_mut().push(Value::Array(vec![
                    "onHumanSignal".into(),
                    id.into(),
                    user.into(),
                    positive.into(),
                    context_value(context),
                ]));
                Ok(())
            },
        )),
        on_warning_verdict: Some(Rc::new(
            move |rule: &WarnedRule, user: &str, accepted: bool, context: &ReactionContext| {
                c.borrow_mut().push(Value::Array(vec![
                    "onWarningVerdict".into(),
                    rule_value(rule),
                    user.into(),
                    accepted.into(),
                    context_value(context),
                ]));
                Ok(())
            },
        )),
    }
}

/// Hooks that note their call; the one named `which` then throws.
fn failing_hooks(calls: &Seen, which: &str) -> FeedbackHandlerOptions {
    let hook = |own: &'static str| {
        let (calls, fails) = (calls.clone(), own == which);
        move |id: &str| {
            calls
                .borrow_mut()
                .push(Value::Array(vec![own.into(), id.into()]));
            if fails {
                return Err(AppError::new(format!("{own} fails")));
            }
            Ok(())
        }
    };
    let (reaction, signal, verdict) = (
        hook("onReaction"),
        hook("onHumanSignal"),
        hook("onWarningVerdict"),
    );
    FeedbackHandlerOptions {
        on_reaction: Some(Rc::new(move |it, _| reaction(it.id.as_str()))),
        on_human_signal: Some(Rc::new(move |id, _, _, _| signal(id))),
        on_warning_verdict: Some(Rc::new(move |rule, _, _, _| verdict(&rule.instinct_id))),
    }
}

fn reaction(p: &Value) -> ReactionParams {
    ReactionParams {
        instinct_ids: strings(p.get("instinctIds").unwrap()),
        user_id: string(p, "userId"),
        source: FeedbackSource::parse(&string(p, "source").unwrap()).unwrap(),
        context: ReactionContext {
            run_id: string(p, "runId"),
            requester_user_id: string(p, "requesterUserId"),
            warned_rules: p.get("warnedRules").map(rules),
        },
    }
}

fn materialized(made: &Materialized) -> Value {
    Shape::new()
        .put("artifact", artifact_value(&made.artifact))
        .put("proposalCreated", made.proposal_created)
        .put("created", made.created)
        .done()
}

impl World {
    fn matches(&self, matches: &[PatternMatch]) -> Value {
        if self.in_full {
            found_in_full(matches)
        } else {
            found(matches)
        }
    }

    /// One retrieval by a retriever made for it, and the metrics row it wrote.
    async fn retrieve(
        &self,
        setup: &Value,
        query: JsString,
        max: Option<f64>,
        user: Option<String>,
    ) -> Value {
        let metrics = Rc::new(MetricsStorage::new(self.db.clone(), ":memory:"));
        metrics.initialize().unwrap();
        let semantic = setup.get("semantic").and_then(Value::as_bool) == Some(true);
        let matcher = if semantic {
            &self.semantic
        } else {
            &self.matcher
        };
        let retriever = InstinctRetriever::new(
            matcher.clone(),
            InstinctRetrieverOptions {
                storage: Some(self.storage.clone()),
                scope_context: setup.get("scope").map(scope),
                metrics_recorder: Some(Rc::new(MetricsRecorder::new(metrics.clone()))),
                on_outcome: None,
            },
        );
        let result = match retriever.get_insights_for_task(query, max, user).await {
            Ok(result) => Shape::new()
                .put("insights", js_texts(&result.insights))
                .put("matchedInstinctIds", texts(&result.matched_instinct_ids))
                .done(),
            Err(error) => error.to_string().as_str().into(),
        };
        let rows = metrics.get_retrieval_metrics(None).unwrap();
        let rows = rows.iter().map(|row| {
            Shape::new()
                .put("retrievalTimeMs", row.retrieval_time_ms)
                .put("candidatesLoaded", row.candidates_loaded)
                .put("instinctsScanned", row.instincts_scanned)
                .put("scopeFiltered", row.scope_filtered)
                .put("insightsReturned", row.insights_returned)
                .done()
        });
        let rows = Value::Array(rows.collect());
        metrics.close().unwrap();
        Value::Array(vec![result, rows])
    }

    fn rows(&self, sql: String) -> Result<Value, (String, String)> {
        let (db, handle) = self.storage.get_database().unwrap();
        db.with(&handle, move |c| {
            sb_sqlite::all(c, &sql, &[])
                .map(|rows| Value::Array(rows.into_iter().map(Value::Object).collect()))
        })
        .map_err(|e| (e.name().to_string(), e.message().to_string()))
    }

    fn stored(&self) -> Vec<Instinct> {
        self.storage
            .get_instincts(&InstinctFilter::default())
            .unwrap()
    }

    fn artifact_ids(&self) -> Vec<String> {
        let rows = self
            .rows("SELECT id FROM runtime_artifacts ORDER BY rowid".into())
            .unwrap();
        rows.as_array()
            .unwrap()
            .iter()
            .map(|r| text(r.get("id").unwrap()))
            .collect()
    }

    async fn step(&self, op: &str, a: &[Value]) -> Result<Value, (String, String)> {
        let arg = |i: usize| a.get(i).cloned().unwrap_or(Value::Null);
        let word = |i: usize| text(&arg(i));
        let opt = |i: usize| {
            a.get(i)
                .and_then(Value::as_str)
                .map(|s| s.to_string_lossy())
        };
        let num = |i: usize| a.get(i).and_then(Value::as_number);
        fn fail(e: impl std::fmt::Display) -> (String, String) {
            ("Error".into(), e.to_string())
        }
        Ok(match op {
            "tick" => {
                sleep_until(sb_rt::date_now() + num(0).unwrap()).await;
                Value::Null
            }
            "create" => {
                self.storage
                    .create_instinct(&instinct(&arg(0)), None)
                    .map_err(fail)?;
                Value::Null
            }
            "scope" => {
                self.storage
                    .add_instinct_scope_v2(&word(0), &word(1), opt(2).as_deref(), opt(3).as_deref())
                    .map_err(fail)?;
                Value::Null
            }
            "trajectory" => {
                self.storage
                    .create_trajectory(trajectory(&arg(0)))
                    .map_err(fail)?;
                self.storage.flush().map_err(fail)?;
                Value::Null
            }
            "sql" => self.rows(word(0))?,
            "exec" => {
                self.rows(word(0))?;
                Value::Null
            }
            "evaluate" => {
                let found = self.engine.evaluate(&word(0), &self.stored());
                let matches = found
                    .matches
                    .iter()
                    .map(|m| {
                        Shape::new()
                            .put("instinctId", m.instinct_id.as_str())
                            .maybe("tier", m.tier.map(|t| t.as_str()))
                            .maybe("action", m.action.map(|a| a.as_str()))
                            .put("reason", m.reason.as_str())
                            .done()
                    })
                    .collect();
                Shape::new()
                    .put("action", found.action.as_str())
                    .put("matches", Value::Array(matches))
                    .put("toolName", found.tool_name.as_str())
                    .done()
            }
            "logIntervention" => {
                self.engine
                    .log_intervention(&word(0), &word(1), &word(2), &word(3), opt(4).as_deref())
                    .map_err(fail)?;
                Value::Null
            }
            "forError" => {
                let input = arg(0);
                let options = arg(1);
                let matches = self
                    .matcher
                    .find_instincts_for_error(
                        &PatternMatchInput {
                            error_code: string(&input, "errorCode"),
                            error_message: input.get("errorMessage").map(js),
                            error_category: None,
                            file_path: string(&input, "filePath"),
                            tool_name: string(&input, "toolName"),
                            language: None,
                            context: input.get("context").and_then(|c| c.as_object().cloned()),
                            session_id: None,
                        },
                        ErrorMatchOptions {
                            min_confidence: number(&options, "minConfidence"),
                            admit: options.get("refuse").map(|v| {
                                let refused = strings(v);
                                Box::new(move |m: &PatternMatch| {
                                    !refused.iter().any(|r| r == m.r#type.as_str())
                                }) as _
                            }),
                            max_results: number(&options, "maxResults"),
                            status_filter: options
                                .get("statusFilter")
                                .map(|v| strings(v).iter().map(|s| s.as_str().into()).collect()),
                            user_id: string(&options, "userId"),
                        },
                    )
                    .map_err(fail)?;
                self.matches(&matches)
            }
            "similar" | "similarSemantic" => {
                let matcher = if op == "similar" {
                    &self.matcher
                } else {
                    &self.semantic
                };
                let matches = matcher
                    .find_similar_instincts(js(&arg(0)), similar_options(&arg(1)))
                    .await
                    .map_err(fail)?;
                self.matches(&matches)
            }
            "thumbsUp" | "thumbsDown" => {
                let params = reaction(&arg(0));
                if op == "thumbsUp" {
                    self.feedback.handle_thumbs_up(&params).map_err(fail)?;
                } else {
                    self.feedback.handle_thumbs_down(&params).map_err(fail)?;
                }
                Value::Null
            }
            "reactFailing" => {
                let hooks = failing_hooks(&self.calls, &word(0));
                let feedback = FeedbackHandler::new(self.storage.clone(), hooks);
                let params = reaction(&arg(2));
                if word(1) == "handleThumbsUp" {
                    feedback.handle_thumbs_up(&params).map_err(fail)?;
                } else {
                    feedback.handle_thumbs_down(&params).map_err(fail)?;
                }
                Value::Null
            }
            "teach" => {
                let p = arg(0);
                self.feedback
                    .handle_teaching(
                        js(p.get("content").unwrap()),
                        &string(&p, "scopeType").unwrap().as_str().into(),
                        string(&p, "userId").as_deref(),
                    )
                    .map_err(fail)?;
                Value::Null
            }
            "correct" => {
                let p = arg(0);
                self.feedback
                    .handle_correction(&CorrectionRecord {
                        original: js(p.get("original").unwrap()),
                        corrected: js(p.get("corrected").unwrap()),
                        source: FeedbackSource::parse(&string(&p, "source").unwrap()).unwrap(),
                        user_id: string(&p, "userId"),
                        instinct_ids: p.get("instinctIds").map(strings),
                    })
                    .map_err(fail)?;
                Value::Null
            }
            "ledgerRecord" => {
                let p = arg(3);
                self.ledger.record(
                    &word(0),
                    &word(1),
                    &word(2),
                    &ResponseAttribution {
                        instinct_ids: strings(p.get("instinctIds").unwrap()),
                        warned_rules: rules(p.get("warnedRules").unwrap()),
                        run_id: string(&p, "runId"),
                        requester_user_id: string(&p, "requesterUserId"),
                    },
                );
                Value::Null
            }
            "ledgerResolve" => self
                .ledger
                .resolve(&word(0), &word(1), opt(2).as_deref())
                .map_or(Value::Null, |a| attribution_value(&a)),
            "ledgerPrune" => {
                self.clock.set(self.clock.get() + num(0).unwrap_or(0.0));
                self.ledger.prune().map_err(fail)?.into()
            }
            "seed" => {
                let deps = a.first().filter(|v| !matches!(v, Value::Null)).map(|v| {
                    let flag = |key| v.get(key).and_then(Value::as_bool) == Some(true);
                    StradaDepsStatus {
                        core_installed: flag("coreInstalled"),
                        modules_installed: flag("modulesInstalled"),
                        mcp_installed: flag("mcpInstalled"),
                        ..Default::default()
                    }
                });
                seed_all_framework_conventions(self.storage.clone(), deps)
                    .await
                    .map_err(fail)?;
                Value::Null
            }
            "materialize" => {
                let id = word(0);
                let it = self
                    .stored()
                    .into_iter()
                    .find(|i| i.id.as_str() == id)
                    .unwrap();
                let made = self
                    .manager
                    .materialize_shadow_artifact(&it, opt(1).as_deref())
                    .map_err(fail)?;
                materialized(&made)
            }
            "materializeRaw" => {
                let made = self
                    .manager
                    .materialize_shadow_artifact(&instinct(&arg(0)), opt(1).as_deref())
                    .map_err(fail)?;
                materialized(&made)
            }
            "match" => {
                let p = arg(0);
                let matches = self
                    .manager
                    .match_for_task(&MatchForTaskParams {
                        task_description: js(p.get("taskDescription").unwrap()),
                        task_type: TaskType::parse(&string(&p, "taskType").unwrap()).unwrap(),
                        project_world_fingerprint: p.get("projectWorldFingerprint").map(js),
                        available_tool_names: strings(p.get("availableToolNames").unwrap()),
                        max_matches: number(&p, "maxMatches"),
                        user_id: string(&p, "userId"),
                    })
                    .map_err(fail)?;
                Shape::new()
                    .put(
                        "active",
                        Value::Array(matches.active.iter().map(match_value).collect()),
                    )
                    .put(
                        "shadow",
                        Value::Array(matches.shadow.iter().map(match_value).collect()),
                    )
                    .done()
            }
            "record" => {
                let p = arg(0);
                let ids = self.artifact_ids();
                let of = |picks: Value| -> Vec<String> {
                    picks
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|p| {
                            let p = p.as_number().unwrap() as usize;
                            ids.get(p % ids.len().max(1))
                                .cloned()
                                .unwrap_or_else(|| "none".into())
                        })
                        .collect()
                };
                let verdict = match string(&p, "verdict").unwrap().as_str() {
                    "clean" => Verdict::Clean,
                    "retry" => Verdict::Retry,
                    _ => Verdict::Failure,
                };
                let updated = self
                    .manager
                    .record_evaluation(&RuntimeArtifactEvaluationInput {
                        artifact_ids: of(arg(1)),
                        exposed_artifact_ids: of(arg(2)),
                        presented_instinct_ids: p
                            .get("presentedInstinctIds")
                            .map(strings)
                            .unwrap_or_default(),
                        identity_key: string(&p, "identityKey"),
                        verdict,
                        blocker: p.get("blocker").and_then(Value::as_bool).unwrap(),
                        reason: js(p.get("reason").unwrap()),
                        failure_fingerprint: p.get("failureFingerprint").map(js),
                    })
                    .map_err(fail)?;
                Value::Array(updated.iter().map(artifact_value).collect())
            }
            "recent" => {
                let p = arg(1);
                let found = self
                    .manager
                    .get_recent_artifacts_for_identity(
                        &word(0),
                        &RecentArtifactsOptions {
                            states: p
                                .get("states")
                                .map(|v| strings(v).iter().map(|s| s.as_str().into()).collect()),
                            limit: number(&p, "limit"),
                        },
                    )
                    .map_err(fail)?;
                Value::Array(found.iter().map(artifact_value).collect())
            }
            "replayInsights" => {
                let p = arg(0);
                let found = self
                    .trajectories
                    .get_insights_for_task(&InsightsParams {
                        task_description: js(p.get("taskDescription").unwrap()),
                        project_world_fingerprint: string(&p, "projectWorldFingerprint"),
                        max_insights: number(&p, "maxInsights"),
                        user_id: string(&p, "userId"),
                        project_id: string(&p, "projectId"),
                    })
                    .map_err(fail)?;
                Shape::new()
                    .put("insights", js_texts(&found.insights))
                    .put("matchedTrajectoryIds", texts(&found.matched_trajectory_ids))
                    .done()
            }
            "replayRun" => {
                let p = arg(0);
                let found = self
                    .trajectories
                    .get_replay_context_for_task_run(
                        &string(&p, "taskRunId").unwrap(),
                        string(&p, "chatId").as_deref(),
                    )
                    .map_err(fail)?;
                Shape::new()
                    .put("found", found.found)
                    .put("replayContext", replay_context_value(found.replay_context))
                    .done()
            }
            "insights" => {
                let found = self
                    .retriever
                    .get_insights_for_task(js(&arg(0)), num(1), opt(2))
                    .await
                    .map_err(fail)?;
                Shape::new()
                    .put("insights", js_texts(&found.insights))
                    .put("matchedInstinctIds", texts(&found.matched_instinct_ids))
                    .done()
            }
            "matched" => {
                let found = self
                    .retriever
                    .get_matched_instincts(js(&arg(0)), num(1), opt(2))
                    .await
                    .map_err(fail)?;
                Value::Array(found.iter().map(|i| i.id.as_str().into()).collect())
            }
            "retrieve" => self.retrieve(&arg(0), js(&arg(1)), num(2), opt(3)).await,
            "outcomeFailing" => {
                let retriever = InstinctRetriever::new(
                    self.matcher.clone(),
                    InstinctRetrieverOptions {
                        storage: Some(self.storage.clone()),
                        on_outcome: Some(Rc::new(|_: &str, _| {
                            Err(AppError::new("onOutcome fails"))
                        })),
                        ..Default::default()
                    },
                );
                retriever
                    .record_outcome(&word(0), a[1].as_bool().unwrap())
                    .map_err(fail)?;
                Value::Null
            }
            "close" => {
                self.storage.close().map_err(fail)?;
                Value::Null
            }
            "outcome" => {
                self.retriever
                    .record_outcome(&word(0), a[1].as_bool().unwrap())
                    .map_err(fail)?;
                Value::Null
            }
            other => panic!("no step {other}"),
        })
    }
}

pub fn run(steps: &Value, in_full: bool) -> Value {
    let steps = steps.as_array().unwrap().to_vec();
    // The pure cases pin this thread's clock; here it follows the runtime's.
    test_hooks::set_now(None);
    test_hooks::count_random_from(Some(0));
    let root = TempDir::new().unwrap();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        sleep_until(T0).await;
        let db = Db::spawn().unwrap();
        let storage = LearningStorage::with_strada_home(
            db.clone(),
            root.join("learning.db"),
            root.join("home"),
        );
        storage.initialize().unwrap();
        let calls: Seen = Rc::default();
        let events: Seen = Rc::default();
        let bus = Rc::new(Events(events.clone()));
        let matcher = PatternMatcher::new(
            storage.clone(),
            PatternMatcherOptions {
                embedder: None,
                event_bus: Some(bus.clone()),
            },
        );
        let semantic = PatternMatcher::new(
            storage.clone(),
            PatternMatcherOptions {
                embedder: Some(Rc::new(Embedder(calls.clone()))),
                event_bus: Some(bus),
            },
        );
        let clock: Rc<Cell<f64>> = Rc::default();
        let ledger = ResponseAttributionLedger::new(
            storage.clone(),
            Some(Box::new({
                let clock = clock.clone();
                move || sb_rt::date_now() + clock.get()
            })),
        );
        let outcomes = calls.clone();
        let retriever = InstinctRetriever::new(
            semantic.clone(),
            InstinctRetrieverOptions {
                storage: Some(storage.clone()),
                on_outcome: Some(Rc::new(move |id: &str, success: bool| {
                    outcomes.borrow_mut().push(Value::Array(vec![
                        "onOutcome".into(),
                        id.into(),
                        success.into(),
                    ]));
                    Ok(())
                })),
                scope_context: Some(ScopeContext {
                    project_path: "/p".into(),
                    scope_filter: ScopeFilterMode::parse("all").unwrap(),
                    user_id: None,
                    max_age_days: Some(5.0),
                    recency_boost: 1.2,
                    scope_boost: 1.5,
                    current_boot_count: None,
                    current_session_id: Some("now".into()),
                }),
                metrics_recorder: None,
            },
        );
        let world = World {
            in_full,
            root,
            db,
            engine: InterventionEngine::new(storage.clone()),
            feedback: FeedbackHandler::new(storage.clone(), hooks(&calls)),
            manager: RuntimeArtifactManager::new(storage.clone()),
            trajectories: TrajectoryReplayRetriever::new(storage.clone(), Some(20.0)),
            storage,
            calls,
            matcher,
            semantic,
            ledger,
            clock,
            retriever,
        };
        let mut results = Vec::new();
        for step in &steps {
            let step = step.as_array().unwrap();
            let op = text(&step[0]);
            world.calls.borrow_mut().clear();
            events.borrow_mut().clear();
            let answer = world.step(&op, &step[1..]).await;
            let mut result = Object::new();
            match answer {
                Ok(value) => result.insert("ok", value),
                Err((_, message)) if world.in_full => {
                    result.insert("err", message.replace(&world.root.path(), "$T").as_str())
                }
                Err((name, message)) => result.insert(
                    "err",
                    Shape::new()
                        .put("name", name.as_str())
                        .put(
                            "message",
                            message.replace(&world.root.path(), "$T").as_str(),
                        )
                        .done(),
                ),
            };
            if !world.calls.borrow().is_empty() {
                result.insert("calls", Value::Array(world.calls.borrow().clone()));
            }
            if !events.borrow().is_empty() {
                result.insert("events", Value::Array(events.borrow().clone()));
            }
            results.push(Value::Object(result));
        }
        let _ = world.storage.close();
        renamed(&Value::Array(results))
    })
    .unwrap()
}

/// Timers take at most 2^31 ms at a time.
async fn sleep_until(at: f64) {
    while sb_rt::date_now() < at {
        sb_rt::sleep((at - sb_rt::date_now()).min(1e9)).await;
    }
}
