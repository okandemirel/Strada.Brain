//! The recorded planner world (`record-planner.ts`): prompts, scripted replies, coverage.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Mutex, PoisonError};

use async_trait::async_trait;
use sb_acceptance::campaign::gdd_scope::{GddAsks, GddScope, measure_gdd_scope};
use sb_acceptance::campaign::requirement_identity::requirement_text;
use sb_acceptance::campaign::types::PlannedLadder;
use sb_campaign::campaign::campaign_planner::{
    CampaignPlanner, CoverageIdentityOptions, CoverageMilestone, CoverageResolutionOptions,
    EvidenceBearingMilestone, PlanningText, closing_fact, group_headings_into_milestones,
    looks_like_json_echo, names_content, planner_system, quotable_facts_of, quote_is_about,
    requirement_tokens, says_it_is_not_there, split_gdd_sections, window_gdd,
};
use sb_config::config::scope_gate_mode::ScopeGateMode;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, TokenUsage,
    ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::logger::capture::{self, CapturedLine};
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_replay::{Case, Outcome, assert_replay, object};
use sb_values::campaign::campaign_planner::balanced_json_objects;
use sha2::{Digest, Sha256};

fn text(value: &Value, key: &str) -> Option<JsString> {
    value.get(key).and_then(Value::as_str).cloned()
}

fn plain(value: &Value, key: &str) -> Option<String> {
    text(value, key).map(|t| t.to_string_lossy())
}

fn list(value: &Value, key: &str) -> Vec<JsString> {
    value
        .get(key)
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(|v| v.as_str().cloned())
        .collect()
}

fn strings(all: &[JsString]) -> Value {
    Value::Array(all.iter().cloned().map(Value::String).collect())
}

fn count(n: usize) -> Value {
    Value::Number(n as f64)
}

/// A long text as the recorder keeps it: its hash and its length.
fn held(text: &JsString) -> Value {
    if text.len() <= 6000 {
        return Value::String(text.clone());
    }
    let hash: String = Sha256::digest(text.to_string_lossy().as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    object([
        ("sha256", hash.as_str().into()),
        ("length", count(text.len())),
    ])
}

struct Scripted {
    replies: Vec<Value>,
    at: Cell<usize>,
    calls: Rc<RefCell<Vec<Value>>>,
}

#[async_trait(?Send)]
impl IAIProvider for Scripted {
    fn name(&self) -> String {
        "scripted".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }

    async fn chat(
        &self,
        system: &JsString,
        messages: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let user = sent_text(&messages);
        self.calls.borrow_mut().push(object([
            ("system", held(system)),
            ("user", held(&user)),
            (
                "maxTokens",
                options
                    .and_then(|o| o.max_tokens)
                    .map_or(Value::Null, Value::Number),
            ),
        ]));
        let at = self.at.get();
        self.at.set(at + 1);
        let reply = &self.replies[at.min(self.replies.len() - 1)];
        if let Some(error) = plain(reply, "error") {
            return Err(AppError::new(error));
        }
        Ok(ProviderResponse {
            text: text(reply, "text").unwrap(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: Some(TokenUsage {
                input_tokens: 1.0,
                output_tokens: 1.0,
                total_tokens: 2.0,
                cache_creation_input_tokens: None,
                cache_read_input_tokens: None,
                cache_read_field: None,
            }),
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

fn sent_text(messages: &[ConversationMessage]) -> JsString {
    let ConversationMessage::User(message) = &messages[0] else {
        panic!("not a user message");
    };
    let UserContent::Text(text) = &message.content else {
        panic!("not text");
    };
    text.clone()
}

fn planner(input: &Value, calls: &Rc<RefCell<Vec<Value>>>) -> CampaignPlanner {
    let health = ProviderHealthRegistry::new(Default::default(), Default::default());
    if input.get("cooling") == Some(&Value::Bool(true)) {
        health.record_quota_exhausted("scripted", "429 quota exhausted");
    }
    let provider: Option<Rc<dyn IAIProvider>> = if input.get("none") == Some(&Value::Bool(true)) {
        None
    } else {
        Some(Rc::new(Scripted {
            replies: input
                .get("replies")
                .and_then(Value::as_array)
                .unwrap()
                .to_vec(),
            at: Cell::new(0),
            calls: calls.clone(),
        }))
    };
    CampaignPlanner::new(provider, Some(false), health)
}

fn gate(value: Option<String>) -> Option<ScopeGateMode> {
    value.map(|g| match g.as_str() {
        "off" => ScopeGateMode::Off,
        "shadow" => ScopeGateMode::Shadow,
        "on" => ScopeGateMode::On,
        other => panic!("gate {other}"),
    })
}

fn ladder_value(planned: &PlannedLadder) -> Value {
    let milestones = planned
        .ladder
        .milestones
        .iter()
        .map(|m| {
            object([
                ("title", Value::String(m.title.clone())),
                ("prompt", Value::String(m.prompt.clone())),
                ("coveredSections", strings(&m.covered_sections)),
                ("deliverables", strings(&m.deliverables)),
            ])
        })
        .collect();
    object([
        ("milestones", Value::Array(milestones)),
        ("excluded", strings(&planned.ladder.excluded)),
        ("uncoveredSections", strings(&planned.uncovered_sections)),
        ("totalSections", Value::Number(planned.total_sections)),
        ("minMilestones", Value::Number(planned.min_milestones)),
        ("maxMilestones", Value::Number(planned.max_milestones)),
    ])
}

fn flag(value: &Value, key: &str) -> Option<bool> {
    value.get(key).and_then(Value::as_bool)
}

fn evidence(m: &Value) -> EvidenceBearingMilestone {
    let some_list = |key| m.get(key).and_then(Value::as_array).map(|_| list(m, key));
    EvidenceBearingMilestone {
        status: plain(m, "status"),
        test_verdict: text(m, "testVerdict"),
        test_verdict_unfiltered: flag(m, "testVerdictUnfiltered"),
        commit_note: text(m, "commitNote"),
        structure_findings: some_list("structureFindings"),
        gdd_claims: some_list("gddClaims"),
    }
}

fn milestones(input: &Value) -> Vec<CoverageMilestone> {
    input
        .get("milestones")
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .map(|m| CoverageMilestone {
            title: text(m, "title").unwrap(),
            result_excerpt: text(m, "resultExcerpt"),
            evidence: evidence(m),
            coverage_gap: text(m, "coverageGap"),
            coverage_closed: flag(m, "coverageClosed"),
            coverage_closed_revision: plain(m, "coverageClosedRevision"),
        })
        .collect()
}

fn milestones_untitled(input: &Value) -> Vec<EvidenceBearingMilestone> {
    input
        .get("milestones")
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .map(evidence)
        .collect()
}

/// The scope a case is about: measured from its document, or as a test built it.
fn scope_of(input: &Value) -> GddScope {
    let Some(scope) = input.get("scope") else {
        return measure_gdd_scope(text(input, "gdd").unwrap()).unwrap();
    };
    let number = |key| scope.get(key).and_then(Value::as_number);
    let asks = scope.get("asks").unwrap();
    let asked = |key| flag(asks, key) == Some(true);
    GddScope {
        headings: list(scope, "headings"),
        elements: number("elements").unwrap() as usize,
        levels: number("levels"),
        screens: number("screens").unwrap() as usize,
        asks: GddAsks {
            audio: asked("audio"),
            save: asked("save"),
            onboarding: asked("onboarding"),
            settings: asked("settings"),
            performance: asked("performance"),
            build: asked("build"),
            ui: asked("ui"),
        },
        min_milestones: number("minMilestones").unwrap(),
        max_milestones: number("maxMilestones").unwrap(),
    }
}

/// `{ ok, calls }` or `{ error, calls }`.
fn answered(result: Result<Value, String>, calls: &Rc<RefCell<Vec<Value>>>) -> Value {
    let calls = Value::Array(calls.borrow().clone());
    match result {
        Ok(ok) => object([("ok", ok), ("calls", calls)]),
        Err(error) => object([("error", error.as_str().into()), ("calls", calls)]),
    }
}

fn brief_value(out: &PlanningText) -> [(&'static str, Value); 4] {
    [
        ("text", held(&out.text)),
        ("briefed", Value::Bool(out.briefed)),
        ("sections", count(out.sections)),
        ("failed", count(out.failed)),
    ]
}

async fn call(op: String, input: Value, captured: bool) -> Value {
    let calls: Rc<RefCell<Vec<Value>>> = Rc::default();
    match op.as_str() {
        "plan" => {
            let path = text(&input, "gddPath");
            let note = text(&input, "styleNote");
            let result = planner(&input, &calls)
                .plan_milestones(
                    &text(&input, "gdd").unwrap(),
                    path.as_ref(),
                    note.as_ref(),
                    gate(plain(&input, "scopeGate")),
                )
                .await;
            answered(
                result.map(|p| ladder_value(&p)).map_err(|e| e.to_string()),
                &calls,
            )
        }
        "complete" => {
            let result = planner(&input, &calls)
                .complete(
                    &plain(&input, "system").unwrap(),
                    &text(&input, "user").unwrap(),
                )
                .await;
            answered(result.map(Value::String).map_err(|e| e.to_string()), &calls)
        }
        "brief" => {
            let out = planner(&input, &calls)
                .gdd_for_planning(&text(&input, "gdd").unwrap())
                .await
                .unwrap();
            let [text, briefed, sections, failed] = brief_value(&out);
            // A case captured from a test keeps `{ ok, calls }`; a recorded one is flat.
            if captured {
                let ok = object([text, briefed, sections, failed]);
                return answered(Ok(ok), &calls);
            }
            object([
                text,
                briefed,
                sections,
                failed,
                ("calls", Value::Array(calls.borrow().clone())),
            ])
        }
        "audit" => {
            let raw = input.get("options");
            let option = |key| raw.and_then(|o| plain(o, key));
            let options = CoverageIdentityOptions {
                gdd_sha256: option("gddSha256"),
                gdd_revision: raw
                    .and_then(|o| o.get("gddRevision"))
                    .and_then(Value::as_number),
                tree_revision: option("treeRevision"),
            };
            let result = planner(&input, &calls)
                .audit_coverage(&text(&input, "gdd").unwrap(), &milestones(&input), &options)
                .await;
            // The port always stamps identities (the one product caller asks for them); a test
            // that did not is compared on the requirements' text.
            let stamped = raw.and_then(|o| o.get("identity")) == Some(&Value::Bool(true));
            let result = result.map(|missing| {
                if stamped {
                    return strings(&missing);
                }
                let texts: Vec<JsString> = missing
                    .iter()
                    .map(|m| requirement_text(m).unwrap())
                    .collect();
                strings(&texts)
            });
            answered(result.map_err(|e| e.to_string()), &calls)
        }
        "resolve" => {
            let options = input
                .get("options")
                .filter(|o| o.as_object().is_some())
                .map(|o| CoverageResolutionOptions {
                    revision: plain(o, "revision"),
                });
            let result = planner(&input, &calls)
                .resolve_coverage_gaps(
                    &text(&input, "gdd").unwrap(),
                    &list(&input, "requirements"),
                    &milestones(&input),
                    options.as_ref(),
                )
                .await;
            answered(
                result
                    .map(|g| {
                        object([
                            ("closed", strings(&g.closed)),
                            ("open", strings(&g.open)),
                            ("unasked", strings(&g.unasked)),
                        ])
                    })
                    .map_err(|e| e.to_string()),
                &calls,
            )
        }
        other => panic!("op {other}"),
    }
}

fn pure(case: &Case) -> Option<Value> {
    let input = &case.input;
    let value = match case.op.as_str() {
        "about" => {
            let requirement = plain(input, "requirement").unwrap();
            Value::Array(
                list(input, "facts")
                    .iter()
                    .map(|f| {
                        Value::Bool(quote_is_about(&requirement, &f.to_string_lossy()).unwrap())
                    })
                    .collect(),
            )
        }
        "names" => Value::Bool(names_content(text(input, "line").unwrap().units()).unwrap()),
        "tokens" => Value::Array(
            requirement_tokens(&plain(input, "text").unwrap())
                .into_iter()
                .map(Value::from)
                .collect(),
        ),
        "window" => held(&window_gdd(
            &text(input, "gdd").unwrap(),
            input.get("cap").and_then(Value::as_number),
        )),
        "split" => Value::Array(
            split_gdd_sections(
                &text(input, "gdd").unwrap(),
                input.get("size").and_then(Value::as_number),
                input.get("max").and_then(Value::as_number),
            )
            .unwrap()
            .iter()
            .map(|c| {
                object([
                    ("heading", Value::String(c.heading.clone())),
                    ("text", held(&c.text)),
                ])
            })
            .collect(),
        ),
        "balanced" => strings(&balanced_json_objects(&text(input, "text").unwrap())),
        "content" => Value::Array(
            list(input, "facts")
                .iter()
                .map(|f| {
                    Value::Array(vec![
                        Value::Bool(names_content(f.units()).unwrap()),
                        Value::Bool(says_it_is_not_there(f.units()).unwrap()),
                    ])
                })
                .collect(),
        ),
        "echo" => Value::Array(
            list(input, "texts")
                .iter()
                .map(|t| Value::Bool(looks_like_json_echo(t.units()).unwrap()))
                .collect(),
        ),
        "quotable" => {
            let all = milestones_untitled(input);
            strings(&quotable_facts_of(&all).unwrap())
        }
        "closing" => closing_fact(&text(input, "requirement").unwrap(), &list(input, "facts"))
            .unwrap()
            .map_or(Value::Null, |f| Value::String(f.clone())),
        "facts" => {
            let all: Vec<EvidenceBearingMilestone> =
                milestones(input).into_iter().map(|m| m.evidence).collect();
            let facts = quotable_facts_of(&all).unwrap();
            let requirement = text(input, "requirement").unwrap();
            let closing = closing_fact(&requirement, &facts)
                .unwrap()
                .map_or(Value::Null, |f| Value::String(f.clone()));
            object([("all", strings(&facts)), ("closing", closing)])
        }
        "group" => {
            let scope = scope_of(input);
            Value::Array(
                group_headings_into_milestones(&scope)
                    .unwrap()
                    .iter()
                    .map(|(title, covered)| {
                        object([
                            ("title", Value::String(title.clone())),
                            ("coveredSections", strings(covered)),
                        ])
                    })
                    .collect(),
            )
        }
        "system" => {
            let scope = scope_of(input);
            let system = planner_system(
                &scope,
                flag(input, "saved").unwrap(),
                gate(plain(input, "gate")).unwrap(),
            );
            held(&JsString::from(system.as_str()))
        }
        _ => return None,
    };
    Some(value)
}

fn run(case: &Case, captured: bool) -> Outcome {
    if let Some(value) = pure(case) {
        return Outcome::ok(value);
    }
    let (op, input) = (case.op.clone(), case.input.clone());
    Outcome::ok(sb_rt::run(async move { call(op, input, captured).await }).unwrap())
}

fn fixture(file: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-campaign/W9-CAM1")
        .join(file)
}

/// The captured log is the process's: one test of this file runs at a time.
static LOG: Mutex<()> = Mutex::new(());

/// The lines a case logged, as the recorder kept them beside its input.
fn logged(lines: Vec<CapturedLine>) -> String {
    let lines = lines
        .into_iter()
        .map(|line| {
            Value::Array(vec![
                Value::from(line.level),
                Value::from(line.message.as_str()),
                Value::Object(line.meta),
            ])
        })
        .collect();
    sb_js::json::stringify(&Value::Array(lines)).unwrap()
}

#[test]
fn replays_the_recorded_planner() {
    let _log = LOG.lock().unwrap_or_else(PoisonError::into_inner);
    let dir = sb_replay::TempDir::new().unwrap();
    let file = format!("{}/planner.log", dir.path());
    sb_log::logger::create_logger_with_console("info", &file, Box::new(std::io::sink())).unwrap();
    let mut differing = Vec::new();
    assert_replay(&fixture("planner.json"), |case| {
        capture::start();
        let outcome = run(case, false);
        let actual = logged(capture::take());
        let recorded = case.input.get("logs").map_or_else(
            || "[]".to_owned(),
            |logs| sb_js::json::stringify(logs).unwrap(),
        );
        if actual != recorded {
            differing.push(format!("{}\n  ts   {recorded}\n  rust {actual}", case.name));
        }
        outcome
    });
    assert!(
        differing.is_empty(),
        "{} cases log differently:\n{}",
        differing.len(),
        differing[..differing.len().min(5)].join("\n")
    );
}

/// What the original's own planner and coverage tests asked and were answered, each case under
/// its test's name (`capture.setup.ts`).
#[test]
fn the_original_planner_tests() {
    let _log = LOG.lock().unwrap_or_else(PoisonError::into_inner);
    for file in [
        "tests-planner.json",
        "tests-planner-parse.json",
        "tests-planner-structure.json",
        "tests-planner-usage.json",
        "tests-coverage-audit-retry.json",
        "tests-requirement-identity.json",
        "tests-requirement-identity-closure.json",
    ] {
        assert_replay(&fixture(file), |case| run(case, true));
    }
}
