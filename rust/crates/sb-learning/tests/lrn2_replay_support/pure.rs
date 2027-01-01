//! The calls that stand alone.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::learning::types::{InterventionTier, ScopeType, TrustLevel};
use sb_contracts::skills::types::{SkillInject, SkillManifest, SkillStatus};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_learning::agents::skill_knowledge_selection::{
    SkillKnowledgeEntry, clamp_memory_entry, select_skill_knowledge,
};
use sb_learning::agents::tool_failure_archive::{ArchivedToolFailure, archive_tool_failure};
use sb_learning::learning::feedback::correction_detector::{AgentTurn, CorrectionDetector};
use sb_learning::learning::feedback::learned_text::{MAX_LEARNED_TEXT_CHARS, cap_learned_text};
use sb_learning::learning::feedback::response_attribution::{
    RunResponseParams, RunWarning, append_warning_footer, build_run_response,
};
use sb_learning::learning::feedback::teaching_parser::TeachingParser;
use sb_learning::learning::feedback::teaching_scope::{
    authorized_teaching_scope, may_teach_for_everyone,
};
use sb_learning::learning::feedback::turkish_letters::fold_turkish_letters;
use sb_learning::learning::intervention::intervention_engine::{
    InterventionEngine, TrustContext, TrustSignalKind,
};
use sb_learning::learning::intervention::intervention_types as tiers;
use sb_learning::learning::matching::pattern_matcher as matching;
use sb_learning::learning::pipeline::learning_queue::{
    EnqueueOptions, LearningQueue, LearningQueueOptions, ShutdownOptions, Work,
};
use sb_learning::learning::scoring::confidence_scorer::{
    ConfidenceScorer, ConfidenceScorerConfig, Evidence, get_verdict_score,
};
use sb_learning::test_hooks;

use super::{arg, js, strings, text, texts};
use crate::records::{Shape, instinct, instinct_value, number};

const T0: f64 = 2_000_000_000_000.0;

fn scorer() -> ConfidenceScorer {
    ConfidenceScorer::new(ConfidenceScorerConfig {
        confidence_weights: Some(vec![1.0, 2.0, 3.0, 4.0, 5.0]),
        ..Default::default()
    })
}

fn tier(value: &Value) -> InterventionTier {
    InterventionTier::parse(&text(value)).expect("a tier")
}

fn trust(value: &Value) -> TrustLevel {
    text(value).as_str().into()
}

fn name_of<T>(tier: Option<T>, name: impl Fn(T) -> &'static str) -> Value {
    tier.map_or(Value::Undefined, |t| name(t).into())
}

fn response_value(params: &Value, footer_on: &str) -> Value {
    let warnings = params
        .get("warnings")
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .map(|w| RunWarning {
            instinct_id: text(w.get("instinctId").unwrap()),
            tool_name: text(w.get("toolName").unwrap()),
            name: js(w.get("name").unwrap()),
            seed: w.get("seed").and_then(Value::as_bool).unwrap(),
        })
        .collect();
    let optional = |key| params.get(key).map(text);
    let response = build_run_response(RunResponseParams {
        instinct_ids: strings(params.get("instinctIds").unwrap()),
        warnings,
        run_id: optional("runId"),
        requester_user_id: optional("requesterUserId"),
    })
    .unwrap();
    let footer = append_warning_footer(footer_on, &response.footer);
    let attribution = super::steps::attribution_value(&response.attribution);
    let response = Shape::new()
        .put("attribution", attribution)
        .put("footer", Value::from(response.footer.as_str()))
        .done();
    Value::Array(vec![response, footer.as_str().into()])
}

struct Skill {
    manifest: SkillManifest,
    status: SkillStatus,
    body: Option<JsString>,
}

impl Clone for Skill {
    fn clone(&self) -> Self {
        Skill {
            manifest: self.manifest.clone(),
            status: self.status,
            body: self.body.clone(),
        }
    }
}

impl SkillKnowledgeEntry for Skill {
    fn manifest(&self) -> &SkillManifest {
        &self.manifest
    }
    fn status(&self) -> SkillStatus {
        self.status
    }
    fn body(&self) -> Option<&JsString> {
        self.body.as_ref()
    }
}

fn skill(value: &Value) -> Skill {
    let manifest = value.get("manifest").unwrap();
    Skill {
        manifest: SkillManifest {
            name: text(manifest.get("name").unwrap()),
            version: "1.0.0".into(),
            description: JsString::from("d"),
            author: None,
            homepage: None,
            requires: None,
            capabilities: None,
            inject: manifest
                .get("inject")
                .map(|v| SkillInject::from(text(v).as_str())),
            triggers: manifest
                .get("triggers")
                .map(|v| v.as_array().unwrap().iter().map(js).collect()),
            read_from: Object::new(),
        },
        status: SkillStatus::parse(&text(value.get("status").unwrap())).unwrap(),
        body: value.get("body").map(js),
    }
}

pub fn run(op: &str, input: &Value) -> Value {
    test_hooks::set_now(Some(T0));
    let a = |i| arg(input, i);
    let word = |i| text(&arg(input, i));
    let num = |i: usize| arg(input, i).as_number();
    match op {
        "updateConfidence" => instinct_value(&scorer().update_confidence(
            &instinct(&a(0)),
            a(1).as_bool().unwrap(),
            num(2),
        )),
        "applyEvidence" => instinct_value(&scorer().apply_evidence(
            &instinct(&a(0)),
            Evidence {
                alpha_delta: number(&a(1), "alphaDelta").unwrap(),
                beta_delta: number(&a(1), "betaDelta").unwrap(),
            },
        )),
        "cleanRuns" => scorer()
            .confidence_after_clean_runs(num(0).unwrap(), num(1).unwrap())
            .into(),
        "verdict" => {
            let found = get_verdict_score(a(0).as_bool().unwrap(), num(1));
            Shape::new()
                .put("success", found.success)
                .put("verdictScore", found.verdict_score)
                .done()
        }
        "advanceTrust" => {
            let context = a(1);
            let storage = super::steps::unopened_storage();
            let next = InterventionEngine::new(storage).advance_trust(
                &trust(&a(0)),
                &TrustContext {
                    approvals: number(&context, "approvals").unwrap(),
                    rejections: number(&context, "rejections").unwrap(),
                    signal: if text(context.get("signal").unwrap()) == "approval" {
                        TrustSignalKind::Approval
                    } else {
                        TrustSignalKind::Rejection
                    },
                },
            );
            next.as_str().into()
        }
        "tierOf" => tiers::get_intervention_tier(num(0).unwrap())
            .as_str()
            .into(),
        "actionOf" => tiers::action_from_tier(tier(&a(0))).as_str().into(),
        "cap" => tiers::cap_tier(tier(&a(0)), tier(&a(1))).as_str().into(),
        "lifecycle" => Value::Array(vec![
            tiers::max_tier_for_lifecycle(&word(1)).map_or(Value::Null, |t| t.as_str().into()),
            tiers::is_tier_valid_for_lifecycle(tier(&a(0)), &word(1)).into(),
        ]),
        "trustTier" => Value::Array(vec![
            name_of(
                tiers::max_tier_for_trust(&trust(&a(1))),
                InterventionTier::as_str,
            ),
            tiers::is_trust_level_valid_for_lifecycle(tier(&a(0)), &trust(&a(1))).into(),
        ]),
        "highest" => {
            let matches: Vec<_> = strings(&a(0))
                .iter()
                .map(|name| tiers::InterventionMatch {
                    instinct_id: String::new(),
                    tier: None,
                    action: Some(action(name)),
                    reason: String::new(),
                })
                .collect();
            tiers::highest_priority_action(&matches).as_str().into()
        }
        "levenshtein" => {
            matching::bounded_levenshtein(&js(&a(0)), &js(&a(1)), num(2).unwrap_or(f64::INFINITY))
                .into()
        }
        "stringSimilarity" => {
            matching::string_similarity(&js(&a(0)), &js(&a(1)), num(2).unwrap_or(0.0)).into()
        }
        "combinedSimilarity" => {
            matching::combined_similarity(&js(&a(0)), &js(&a(1)), num(2).unwrap_or(0.0)).into()
        }
        "turkish" => fold_turkish_letters(&word(0)).as_str().into(),
        "isCorrection" => CorrectionDetector::is_correction(&word(0)).into(),
        "teaching" => {
            let found = TeachingParser::parse(&word(0));
            let parsed = Shape::new()
                .put("content", found.content.as_str())
                .maybe("scope", found.scope.as_ref().map(ScopeType::as_str))
                .done();
            Value::Array(vec![
                TeachingParser::is_teaching_intent(&word(0)).into(),
                parsed,
            ])
        }
        "capLearned" => Value::String(cap_learned_text(
            &js(&a(0)),
            num(1).unwrap_or(MAX_LEARNED_TEXT_CHARS),
        )),
        "clampMemory" => Value::String(clamp_memory_entry(&js(&a(0)), num(1).unwrap_or(1200.0))),
        "lastAgentText" => {
            let turns: Vec<AgentTurn> = a(0)
                .as_array()
                .unwrap()
                .iter()
                .map(|t| AgentTurn {
                    role: text(t.get("role").unwrap()),
                    content: t.get("content").cloned().unwrap_or(Value::Null),
                })
                .collect();
            CorrectionDetector::last_agent_text(&turns).map_or(Value::Null, Value::String)
        }
        "teachingScope" => {
            let mut asked = 0.0;
            let requested = a(0).as_str().map(|s| s.to_string_lossy().as_str().into());
            let may = a(1).as_bool().unwrap();
            let scope = authorized_teaching_scope(requested, || {
                asked += 1.0;
                may
            });
            Value::Array(vec![scope.as_str().into(), asked.into()])
        }
        "teachEveryone" => {
            may_teach_for_everyone(a(0).as_str().map(|s| s.to_string_lossy()).as_deref()).into()
        }
        "runResponse" => response_value(&a(0), &word(1)),
        "skills" => {
            let skills: Vec<Skill> = a(0).as_array().unwrap().iter().map(skill).collect();
            let found = select_skill_knowledge(&skills, &js(&a(1)));
            let included: Vec<String> = found
                .included
                .iter()
                .map(|s| s.manifest.name.clone())
                .collect();
            let withheld = found
                .withheld
                .iter()
                .map(|w| {
                    Shape::new()
                        .put("name", w.name.as_str())
                        .put("chars", w.chars)
                        .done()
                })
                .collect();
            Value::Array(vec![texts(&included), Value::Array(withheld)])
        }
        other => panic!("no op {other}"),
    }
}

fn action(name: &str) -> tiers::InterventionAction {
    use tiers::InterventionAction as A;
    [A::AutoApply, A::Warn, A::Suggest, A::Enrich, A::None]
        .into_iter()
        .find(|a| a.as_str() == name)
        .unwrap_or(A::None)
}

fn work(seen: Rc<RefCell<Vec<Value>>>, i: usize, turns: usize, fails: bool) -> Work {
    Box::new(move || {
        sb_rt::start(async move {
            seen.borrow_mut().push(event("start", i));
            for _ in 0..turns {
                sb_rt::yield_now().await;
            }
            seen.borrow_mut().push(event("end", i));
            if fails {
                return Err(AppError::new(format!("work {i} failed")));
            }
            Ok(())
        })
    })
}

fn event(name: &str, i: usize) -> Value {
    Value::Array(vec![name.into(), (i as f64).into()])
}

pub fn stats_value(queue: &LearningQueue) -> Value {
    let s = queue.stats();
    Shape::new()
        .put("queued", s.queued)
        .put("durableQueued", s.durable_queued)
        .put("durableRefused", s.durable_refused)
        .put(
            "durableRefusedWithoutFallback",
            s.durable_refused_without_fallback,
        )
        .done()
}

fn stats(queue: &LearningQueue) -> Value {
    Value::Array(vec!["stats".into(), stats_value(queue)])
}

pub fn queue(input: &Value) -> Value {
    let (options, items, shutdown) = (arg(input, 0), arg(input, 1), arg(input, 2));
    sb_rt::run(async move {
        let seen: Rc<RefCell<Vec<Value>>> = Rc::default();
        let queue = LearningQueue::new(LearningQueueOptions {
            max_queue_size: number(&options, "maxQueueSize"),
            max_durable_queue_size: number(&options, "maxDurableQueueSize"),
        });
        for (i, item) in items.as_array().unwrap().iter().enumerate() {
            let flag = |key| item.get(key).and_then(Value::as_bool).unwrap();
            let fallback = flag("fallback").then(|| {
                let seen = seen.clone();
                Box::new(move || {
                    seen.borrow_mut().push(event("abandoned", i));
                    Ok(())
                }) as _
            });
            let accepted = queue.enqueue(
                work(
                    seen.clone(),
                    i,
                    number(item, "turns").unwrap() as usize,
                    flag("fails"),
                ),
                EnqueueOptions {
                    durable: flag("durable"),
                    label: item
                        .get("label")
                        .and_then(Value::as_str)
                        .map(|l| format!("{}{i}", l.to_string_lossy())),
                    on_abandoned: fallback,
                },
            );
            let mut entry = event("enqueued", i).as_array().unwrap().to_vec();
            entry.push(accepted.into());
            seen.borrow_mut().push(Value::Array(entry));
        }
        let entry = stats(&queue);
        seen.borrow_mut().push(entry);
        let report = queue
            .shutdown(ShutdownOptions {
                deadline_ms: None,
                max_items: number(&shutdown, "maxItems"),
            })
            .await;
        let report = Shape::new()
            .put("durableAbandoned", report.durable_abandoned)
            .put("abandoned", texts(&report.abandoned))
            .put(
                "abandonedWithoutFallback",
                report.abandoned_without_fallback,
            )
            .done();
        seen.borrow_mut()
            .push(Value::Array(vec!["report".into(), report]));
        let entry = stats(&queue);
        seen.borrow_mut().push(entry);
        let late = queue.enqueue(
            Box::new({
                let seen = seen.clone();
                move || {
                    seen.borrow_mut().push(Value::Array(vec!["never".into()]));
                    sb_rt::start(async { Ok(()) })
                }
            }),
            EnqueueOptions::default(),
        );
        seen.borrow_mut()
            .push(Value::Array(vec!["late".into(), late.into()]));
        let seen = seen.borrow().clone();
        Value::Array(seen)
    })
    .unwrap()
}

/// A relative path with `/`, as the recording has it: on Windows the product gives `\`, as the
/// original does there.
fn slashed(path: &Path) -> String {
    let path = path.to_str().unwrap();
    match cfg!(windows) {
        true => path.replace('\\', "/"),
        false => path.to_owned(),
    }
}

fn walk(root: &std::path::Path, dir: &std::path::Path, out: &mut Vec<Value>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            walk(root, &path, out);
        } else {
            let relative = slashed(path.strip_prefix(root).unwrap());
            let content = std::fs::read_to_string(&path).unwrap();
            out.push(Value::Array(vec![relative.into(), content.as_str().into()]));
        }
    }
}

pub fn archive(failures: &Value) -> Value {
    test_hooks::set_now(Some(T0));
    let root = sb_replay::TempDir::new().unwrap();
    let base = root.path();
    let mut written = Vec::new();
    for f in failures.as_array().unwrap() {
        let path = archive_tool_failure(
            &ArchivedToolFailure {
                tool: text(f.get("tool").unwrap()),
                chat_id: text(f.get("chatId").unwrap()),
                input: f.get("input").cloned(),
                content: js(f.get("content").unwrap()),
                at: number(f, "at"),
            },
            &base,
        );
        written.push(match path {
            Ok(Some(path)) => slashed(Path::new(&path).strip_prefix(&base).unwrap())
                .as_str()
                .into(),
            Ok(None) => Value::Null,
            Err(error) => error.message.as_str().into(),
        });
    }
    let mut files = Vec::new();
    walk(base.as_ref(), base.as_ref(), &mut files);
    Value::Array(vec![Value::Array(written), Value::Array(files)])
}
