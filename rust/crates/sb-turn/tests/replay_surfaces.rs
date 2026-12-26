//! Replays `W7-TURN2/surfaces.ts`: the exported clarification, delegation and shared-loop
//! functions. `SB_HELD_OUT_TURN2` names a folder with further recordings.
#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use sb_config::config::config_types::types::tasks::{
    EscalationPolicy, InteractionConfig, InteractionMode,
};
use sb_contracts::agent_core::routing::routing_types::{
    TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::{Outcome, assert_replay};
use sb_turn::agents::loop_recovery_delegation::select_loop_recovery_delegation_tool;
use sb_turn::agents::orchestrator_clarification as clarification;
use sb_turn::agents::orchestrator_loop_shared::{
    first_clause, push_continuation_messages, waits_on_owner,
};
use sb_verify::agents::autonomy::clarification_review::{
    ClarificationReviewDecision, ClarificationReviewEvidence,
};

fn text(value: &Value, key: &str) -> JsString {
    match value.get(key) {
        Some(Value::String(s)) => s.clone(),
        _ => JsString::default(),
    }
}

fn some_text(value: &Value, key: &str) -> Option<JsString> {
    value.get(key).and_then(|v| match v {
        Value::String(s) => Some(s.clone()),
        _ => None,
    })
}

fn list(value: &Value, key: &str) -> Vec<JsString> {
    match value.get(key) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|v| match v {
                Value::String(s) => Some(s.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn strings(value: &Value, key: &str) -> Vec<String> {
    list(value, key)
        .iter()
        .map(JsString::to_string_lossy)
        .collect()
}

fn flag(value: &Value, key: &str) -> bool {
    matches!(value.get(key), Some(Value::Bool(true)))
}

fn task(value: &Value) -> TaskClassification {
    let task = value.get("task").unwrap();
    let name = |key: &str| text(task, key).to_string_lossy();
    TaskClassification {
        r#type: match name("type").as_str() {
            "conversational" => TaskType::Conversational,
            "simple-question" => TaskType::SimpleQuestion,
            "analysis" => TaskType::Analysis,
            "planning" => TaskType::Planning,
            "code-generation" => TaskType::CodeGeneration,
            "debugging" => TaskType::Debugging,
            "refactoring" => TaskType::Refactoring,
            _ => TaskType::CodeReview,
        },
        complexity: match name("complexity").as_str() {
            "trivial" => TaskComplexity::Trivial,
            "simple" => TaskComplexity::Simple,
            "moderate" => TaskComplexity::Moderate,
            _ => TaskComplexity::Complex,
        },
        criticality: match name("criticality").as_str() {
            "low" => TaskCriticality::Low,
            "medium" => TaskCriticality::Medium,
            _ => TaskCriticality::High,
        },
    }
}

fn context(value: &Value) -> clarification::ClarificationContext {
    let config = value.get("config").unwrap();
    // The recording's table of tools: `readOnly` true, false or absent by position.
    const TOOLS: [&str; 11] = [
        "file_read",
        "file_write",
        "grep_search",
        "glob_search",
        "list_directory",
        "delegate_analysis",
        "delegate_code_review",
        "delegate_implementation",
        "code_search",
        "ask_user",
        "show_plan",
    ];
    let metadata: HashMap<String, Option<bool>> = TOOLS
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let read_only = match i % 4 {
                1 => Some(false),
                2 => None,
                _ => Some(true),
            };
            ((*name).to_owned(), read_only)
        })
        .collect();
    clarification::ClarificationContext {
        interaction_config: InteractionConfig {
            mode: if text(config, "mode") == *"silent-first" {
                InteractionMode::SilentFirst
            } else {
                InteractionMode::Standard
            },
            heartbeat_after_ms: 0.0,
            heartbeat_interval_ms: 0.0,
            escalation_policy: if text(config, "escalationPolicy") == *"hard-blockers-only" {
                EscalationPolicy::HardBlockersOnly
            } else {
                EscalationPolicy::Standard
            },
        },
        tool_metadata_by_name: Rc::new(metadata),
    }
}

/// A member's value; the recording writes `undefined` as `{"$js": "undefined"}`.
fn defined(value: &Value, key: &str) -> Option<Value> {
    value.get(key).filter(|v| v.get("$js").is_none()).cloned()
}

fn decision(value: &Value) -> Option<ClarificationReviewDecision> {
    let d = value.get("decision")?;
    if !matches!(d, Value::Object(_)) {
        return None;
    }
    Some(ClarificationReviewDecision {
        decision: defined(d, "decision"),
        reason: some_text(d, "reason"),
        blocking_type: defined(d, "blockingType"),
        recommended_next_action: some_text(d, "recommendedNextAction"),
        question: some_text(d, "question"),
        options: matches!(d.get("options"), Some(Value::Array(_))).then(|| list(d, "options")),
        recommended_option: some_text(d, "recommendedOption"),
    })
}

fn result(value: &Value) -> clarification::ClarificationReviewResult {
    let e = value.get("evidence").unwrap();
    clarification::ClarificationReviewResult {
        decision: decision(value),
        evidence: ClarificationReviewEvidence {
            prompt: text(e, "prompt"),
            draft: text(e, "draft"),
            project_path: text(e, "projectPath").to_string_lossy(),
            recent_steps: list(e, "recentSteps"),
            recent_failures: list(e, "recentFailures"),
            touched_files: strings(e, "touchedFiles"),
            has_local_project_access: flag(e, "hasLocalProjectAccess"),
            can_inspect_locally: flag(e, "canInspectLocally"),
        },
    }
}

fn object(members: Vec<(&str, Option<Value>)>) -> Value {
    let mut out = Object::new();
    for (key, value) in members {
        if let Some(value) = value {
            out.insert(key, value);
        }
    }
    Value::Object(out)
}

fn intervention(found: clarification::ClarificationIntervention) -> Value {
    use clarification::ClarificationKind as Kind;
    let kind = match found.kind {
        Kind::None => "none",
        Kind::Continue => "continue",
        Kind::AskUser => "ask_user",
        Kind::Blocked => "blocked",
    };
    object(vec![
        ("kind", Some(Value::from(kind))),
        ("gate", found.gate.map(Value::String)),
        ("message", found.message.map(Value::String)),
        ("input", found.input.map(Value::Object)),
    ])
}

fn run(op: &str, input: &Value) -> Value {
    let prompt = text(input, "prompt");
    match op {
        "scope" => {
            Value::Bool(clarification::has_local_inspection_scope(&prompt, task(input)).unwrap())
        }
        "inspect" => Value::Bool(
            clarification::can_inspect_locally(
                &context(input),
                &prompt,
                task(input),
                &strings(input, "tools"),
            )
            .unwrap(),
        ),
        "fallback" => Value::String(
            clarification::build_safe_visible_fallback_from_draft(
                &prompt,
                &text(input, "draft"),
                task(input),
                flag(input, "direct"),
            )
            .unwrap(),
        ),
        "choice" => Value::Bool(
            clarification::looks_like_internal_technical_choice(&text(input, "text")).unwrap(),
        ),
        "keep" => Value::Bool(
            clarification::should_keep_clarification_internal(
                &context(input),
                decision(input).as_ref(),
                &text(input, "text"),
                flag(input, "stuck"),
            )
            .unwrap(),
        ),
        "internal" => {
            let d = clarification::to_internal_clarification_decision(decision(input).as_ref());
            object(vec![
                ("decision", d.decision),
                ("reason", d.reason.map(Value::String)),
                (
                    "recommendedNextAction",
                    d.recommended_next_action.map(Value::String),
                ),
            ])
        }
        "draft" => {
            let found = clarification::resolve_draft_clarification_intervention(
                &context(input),
                &text(input, "draft"),
                &result(input),
            )
            .unwrap();
            // A reviewer's question or block always has the `message` key, set or not.
            let asks = matches!(
                found.kind,
                clarification::ClarificationKind::AskUser
                    | clarification::ClarificationKind::Blocked
            );
            let mut out = intervention(found);
            if asks
                && let Value::Object(out) = &mut out
                && !out.iter().any(|(k, _)| *k == "message")
            {
                out.insert("message", Value::Undefined);
            }
            out
        }
        "ask" => {
            let Some(Value::Object(call)) = input.get("input") else {
                panic!("no tool input")
            };
            intervention(
                clarification::resolve_ask_user_clarification_intervention(
                    &context(input),
                    call,
                    &result(input),
                    |v| match v {
                        Value::String(s) => {
                            JsString::from_units(sb_js::trim_units(s.units()).to_vec())
                        }
                        _ => JsString::default(),
                    },
                )
                .unwrap(),
            )
        }
        "tool" => {
            let tools = matches!(input.get("tools"), Some(Value::Array(_)))
                .then(|| strings(input, "tools"));
            select_loop_recovery_delegation_tool(tools.as_deref(), &strings(input, "touched"))
                .map_or(Value::Null, Value::from)
        }
        "clause" => Value::String(first_clause(&prompt)),
        "push" => {
            let mut messages = Vec::new();
            push_continuation_messages(
                some_text(input, "response").as_ref(),
                &mut messages,
                &text(input, "gate"),
            );
            Value::Array(
                messages
                    .iter()
                    .map(|m| Value::Object((**m).clone()))
                    .collect(),
            )
        }
        "waits" => Value::Bool(waits_on_owner(&text(input, "kind").to_string_lossy())),
        other => panic!("unknown op {other}"),
    }
}

#[test]
fn surfaces_replay() {
    let mut paths = vec![
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/sb-turn/W7-TURN2/surfaces.json"),
    ];
    if let Some(dir) = std::env::var_os("SB_HELD_OUT_TURN2") {
        paths.push(PathBuf::from(dir).join("surfaces.json"));
    }
    for path in paths {
        let report = assert_replay(&path, |case| Outcome::Ok(run(&case.op, &case.input)));
        println!("{}: {report}", path.display());
    }
}
