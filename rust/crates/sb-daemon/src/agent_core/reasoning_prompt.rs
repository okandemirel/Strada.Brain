//! `agent-core/reasoning-prompt.ts`.

use sb_js::JsString;
use sb_js::json::{Object, Value, parse_js};
use sb_js::jsre::RegExp;
use sb_js::number::{number_to_string, round};

use super::agent_core_types::{ActionDecision, ActionType, AdjustmentSpec, SourceBoost};
use super::observation_types::AgentObservation;

pub struct ReasoningPromptParams<'a> {
    pub observations: &'a [AgentObservation],
    pub budget_remaining_pct: f64,
    pub active_task_count: f64,
    pub active_foreground_task_count: f64,
    pub learned_insights: &'a [JsString],
    pub recent_history: &'a [AgentObservation],
}

const DECISION_AND_RULES: &[&str] = &[
    "### Decision",
    "",
    "Based on the above, respond with EXACTLY one JSON block:",
    "",
    "```json",
    "{ \"action\": \"execute\", \"goal\": \"description of what to do\", \"batchObservationIds\": [\"the id this goal answers\"], \"reasoning\": \"why\" }",
    "```",
    "",
    "OR",
    "",
    "```json",
    "{ \"action\": \"wait\", \"reasoning\": \"why nothing needs doing right now\" }",
    "```",
    "",
    "OR",
    "",
    "```json",
    "{ \"action\": \"notify\", \"message\": \"what to tell the user\", \"reasoning\": \"why\" }",
    "```",
    "",
    "OR",
    "",
    "```json",
    "{ \"action\": \"escalate\", \"question\": \"what to ask the user\", \"reasoning\": \"why\" }",
    "```",
    "",
    "OR",
    "",
    "```json",
    "{ \"action\": \"batch\", \"batchObservationIds\": [\"id1\", \"id2\"], \"goal\": \"combined goal for these observations\", \"reasoning\": \"why batch\" }",
    "```",
    "",
    "OR",
    "",
    "```json",
    "{ \"action\": \"defer\", \"deferMinutes\": 15, \"reasoning\": \"why defer — will re-check later\" }",
    "```",
    "",
    "OR",
    "",
    "```json",
    "{ \"action\": \"adjust\", \"adjustments\": { \"priorityThreshold\": 50, \"sourceBoost\": { \"source\": \"build\", \"delta\": 10 }, \"reasoningIntervalMs\": 15000 }, \"reasoning\": \"why adjust\" }",
    "```",
    "",
    "Rules:",
    "- Prefer 'wait' when observations are low-priority or informational",
    "- Prefer 'execute' only for actionable, high-priority observations",
    "- An observation marked 'informational' reports something already handled (a trigger fire whose task or approval already exists) or context only: never 'execute' or 'batch' for it — such a goal is refused",
    "- Prefer 'notify' when the user should know about something but no action is needed",
    "- Prefer 'escalate' when you need user input to decide",
    "- Prefer 'batch' when multiple observations are related and should be handled together (max 20 IDs)",
    "- Prefer 'defer' when an observation is not urgent now but should be re-checked later (1-120 minutes)",
    "- Prefer 'adjust' to tune runtime parameters: priorityThreshold (0-100), sourceBoost per source, reasoningIntervalMs (5000-300000)",
    "- If budget is below 20%, only execute for critical issues (build failures, test failures)",
    "- If there are already active tasks, prefer waiting unless something urgent appeared",
    "- If a foreground user task is already running, avoid notify/escalate unless the situation is truly urgent and cannot wait",
];

fn line(parts: &[&str], tail: &JsString) -> JsString {
    let mut out = JsString::from(parts.concat());
    out.push(tail);
    out
}

/// `buildReasoningPrompt`.
pub fn build_reasoning_prompt(params: &ReasoningPromptParams<'_>) -> JsString {
    let mut lines: Vec<JsString> = [
        "## Agent Reasoning",
        "",
        "You are an autonomous agent. Review the observations below and decide what to do.",
        "",
        "### Current Observations",
        "",
    ]
    .map(JsString::from)
    .to_vec();

    for observation in params.observations.iter().take(10) {
        let informational = if observation.actionable {
            ""
        } else {
            ", informational"
        };
        lines.push(line(
            &[
                "- [",
                observation.source.as_str(),
                "] (id: ",
                &observation.id,
                ", priority: ",
                &number_to_string(observation.priority),
                informational,
                ") ",
            ],
            &observation.summary,
        ));
    }

    lines.push("".into());

    if !params.learned_insights.is_empty() {
        lines.push("### Learned Patterns".into());
        lines.push("".into());
        for insight in params.learned_insights.iter().take(5) {
            lines.push(line(&["- "], insight));
        }
        lines.push("".into());
    }

    lines.push("### Status".into());
    for (label, value, unit) in [
        ("Budget remaining", params.budget_remaining_pct, "%"),
        ("Active tasks", params.active_task_count, ""),
        (
            "Foreground user tasks",
            params.active_foreground_task_count,
            "",
        ),
    ] {
        lines.push(format!("- {label}: {}{unit}", number_to_string(value)).into());
    }
    lines.push("".into());

    if !params.recent_history.is_empty() {
        lines.push("### Recent Actions (last 5)".into());
        lines.push("".into());
        let skip = params.recent_history.len().saturating_sub(5);
        for seen in params.recent_history.iter().skip(skip) {
            lines.push(line(&["- [", seen.source.as_str(), "] "], &seen.summary));
        }
        lines.push("".into());
    }

    lines.extend(DECISION_AND_RULES.iter().map(|&l| JsString::from(l)));

    sb_js::js_join(&lines, "\n")
}

fn unread(reasoning: impl Into<JsString>) -> ActionDecision {
    ActionDecision {
        action: ActionType::Wait,
        goal: None,
        message: None,
        question: None,
        reasoning: reasoning.into(),
        batch_observation_ids: None,
        defer_minutes: None,
        adjustments: None,
        unparsed: true,
    }
}

/// The first match of `source`, as the units of `group`.
fn matched(source: &str, text: &[u16], group: usize) -> Option<Vec<u16>> {
    let units: Vec<u16> = source.encode_utf16().collect();
    // The patterns are constants of this file and compile.
    let mut pattern = RegExp::new(&units, "").ok()?;
    let found = pattern.exec(text)?;
    let (from, to) = (*found.captures.get(group)?)?;
    Some(text.get(from..to)?.to_vec())
}

/// `parseReasoningResponse`: a `wait` marked unparsed where there is no decision to read.
pub fn parse_reasoning_response(text: Option<&JsString>) -> ActionDecision {
    let Some(text) = text.filter(|t| !t.is_empty()) else {
        return unread("No response from LLM");
    };

    let block = matched(r"```json\s*([\s\S]*?)```", text.units(), 1).filter(|b| !b.is_empty());
    let json = match block {
        Some(block) => JsString::from_units(sb_js::trim_units(&block).to_vec()),
        None => match matched(r#"\{[\s\S]*"action"[\s\S]*\}"#, text.units(), 0) {
            Some(bare) => JsString::from_units(bare),
            None => return unread("Could not parse LLM response"),
        },
    };
    match parse_js(&json) {
        Ok(raw) => validate_decision(&raw),
        Err(_) => unread("JSON parse failed"),
    }
}

/// `typeof raw.key === "number" && !Number.isNaN(raw.key)`.
fn number(object: &Object, key: &str) -> Option<f64> {
    object
        .get(key)
        .and_then(Value::as_number)
        .filter(|n| !n.is_nan())
}

fn clamp(n: f64, low: f64, high: f64) -> f64 {
    n.max(low).min(high)
}

fn adjustments_of(value: &Value) -> Option<AdjustmentSpec> {
    // An array is an object with none of these members.
    let adj = value.as_object()?;
    let mut spec = AdjustmentSpec {
        priority_threshold: number(adj, "priorityThreshold").map(|n| clamp(round(n), 0.0, 100.0)),
        ..AdjustmentSpec::default()
    };
    if let Some(boost) = adj.get("sourceBoost").and_then(Value::as_object)
        && let Some(source) = boost.get("source").and_then(Value::as_str)
        && let Some(delta) = number(boost, "delta")
    {
        spec.source_boost = Some(SourceBoost {
            source: source.clone(),
            delta: clamp(round(delta), -50.0, 50.0),
        });
    }
    spec.reasoning_interval_ms =
        number(adj, "reasoningIntervalMs").map(|n| clamp(round(n), 5_000.0, 300_000.0));
    (spec != AdjustmentSpec::default()).then_some(spec)
}

fn validate_decision(raw: &Value) -> ActionDecision {
    let obj = match raw {
        Value::Object(obj) => obj,
        // An array is an object too, and names no decision.
        _ => return unread("Invalid response shape"),
    };
    let named = obj
        .get("action")
        .and_then(Value::as_str)
        .map(|a| sb_js::trim_units(a.units()))
        .filter(|a| !a.is_empty());
    let Some(named) = named else {
        return unread("No action in the response");
    };
    let named = JsString::from_units(named.to_vec());
    let Some(action) = ActionType::ALL
        .into_iter()
        .find(|a| named.to_utf8().as_deref() == Some(a.as_str()))
    else {
        return unread(line(&["Unknown action: "], &named));
    };

    let batch_observation_ids = obj
        .get("batchObservationIds")
        .and_then(Value::as_array)
        .map(|ids| {
            ids.iter()
                .filter_map(|id| id.as_str().cloned())
                .take(20)
                .collect::<Vec<_>>()
        })
        .filter(|ids| !ids.is_empty());

    let text = |key: &str| {
        obj.get(key)
            .and_then(Value::as_str)
            .map(|t| t.slice(0, Some(2000)))
    };

    ActionDecision {
        action,
        goal: text("goal"),
        message: text("message"),
        question: text("question"),
        reasoning: text("reasoning").unwrap_or_else(|| "No reasoning provided".into()),
        batch_observation_ids,
        defer_minutes: number(obj, "deferMinutes").map(|n| clamp(round(n), 1.0, 120.0)),
        adjustments: obj.get("adjustments").and_then(adjustments_of),
        unparsed: false,
    }
}
