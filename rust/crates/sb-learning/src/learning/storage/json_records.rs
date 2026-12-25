//! The records that a column keeps as JSON, read and written as `JSON.parse` and
//! `JSON.stringify` see them in the original, which casts what it parsed and checks nothing.
//!
//! A reader keeps the whole object in `read_from` and takes what it can of each named member;
//! a member of another shape reads as its default. A writer keeps `read_from`'s order and its
//! members: a named member whose field still has the value it was read with is written as it
//! was stored (or stays absent), and another takes the field's value. A record with an empty
//! `read_from` is new and writes its named members in the order the TypeScript declares them.
//! A stored value that is not an object, or is an empty one, is kept under [`RAW`].

use sb_contracts::learning::types::{
    ContextCondition, ContextConditionType, ErrorCategory, ErrorDetails, InstinctStats, MatchMode,
    RuntimeArtifactEvaluationRecord, RuntimeArtifactStats, TrajectoryOutcome,
    TrajectoryPhaseReplay, TrajectoryReplayContext, TrajectoryStep, TrajectoryStepResult,
    VerdictDimensions,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;

/// The member a `read_from` keeps a stored value under when it is no object with members.
pub const RAW: &str = "\u{0}raw";

// ─── Values ──────────────────────────────────────────────────────────────────

/// What `JSON.stringify` writes for a field of a record.
pub fn number(n: f64) -> Value {
    Value::Number(n)
}

fn text(s: &JsString) -> Value {
    Value::String(s.clone())
}

fn string(s: &str) -> Value {
    Value::String(s.into())
}

fn get_number(o: &Object, key: &str) -> Option<f64> {
    o.get(key).and_then(Value::as_number)
}

fn get_text(o: &Object, key: &str) -> Option<JsString> {
    o.get(key).and_then(Value::as_str).cloned()
}

fn get_string(o: &Object, key: &str) -> Option<String> {
    o.get(key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
}

fn get_bool(o: &Object, key: &str) -> Option<bool> {
    o.get(key).and_then(Value::as_bool)
}

/// The object a record is read from, and what its `read_from` keeps.
fn members(value: &Value) -> (Object, Object) {
    match value {
        Value::Object(o) if !o.is_empty() => (o.clone(), o.clone()),
        other => {
            let mut kept = Object::new();
            kept.insert(RAW, other.clone());
            (Object::new(), kept)
        }
    }
}

/// `value[key]` as a list of strings; anything else in the list is written as `String` would.
pub fn texts(value: Option<&Value>) -> Vec<JsString> {
    value
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .map(|v| match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => number_to_string(*n).into(),
            Value::Bool(b) => b.to_string().into(),
            _ => "null".into(),
        })
        .collect()
}

pub fn strings(value: Option<&Value>) -> Vec<String> {
    texts(value).iter().map(JsString::to_string_lossy).collect()
}

pub fn text_array(items: &[JsString]) -> Value {
    Value::Array(items.iter().map(text).collect())
}

pub fn string_array(items: &[String]) -> Value {
    Value::Array(items.iter().map(|s| string(s)).collect())
}

pub fn numbers(value: &Value) -> Vec<f64> {
    value
        .as_array()
        .unwrap_or_default()
        .iter()
        .map(|v| v.as_number().unwrap_or(f64::NAN))
        .collect()
}

pub fn number_array(items: &[f64]) -> Value {
    Value::Array(items.iter().copied().map(number).collect())
}

// ─── The writer ──────────────────────────────────────────────────────────────

/// A named member: its name, whether the field still has the value it was read with, and what
/// the field writes (`None` when it is `undefined`).
type Member = (&'static str, bool, Option<Value>);

fn merge(read_from: &Object, fields: Vec<Member>) -> Value {
    let mut out = Object::new();
    if read_from.is_empty() || read_from.contains_key(RAW) {
        for (name, _, value) in fields {
            if let Some(value) = value {
                out.insert(name, value);
            }
        }
        return Value::Object(out);
    }
    for (key, original) in read_from.iter() {
        match fields.iter().find(|(name, ..)| *key == *name) {
            None | Some((_, true, _)) => {
                out.insert(key.clone(), original.clone());
            }
            Some((_, false, Some(value))) => {
                out.insert(key.clone(), value.clone());
            }
            Some((_, false, None)) => {}
        }
    }
    for (name, unchanged, value) in fields {
        if let (false, false, Some(value)) = (read_from.contains_key(name), unchanged, value) {
            out.insert(name, value);
        }
    }
    Value::Object(out)
}

/// The stored value of a record that was no object with members, when nothing changed it.
fn raw_of<T: PartialEq>(record: &T, read_from: &Object, read: fn(&Value) -> T) -> Option<Value> {
    let raw = read_from.get(RAW)?;
    (read(raw) == *record).then(|| raw.clone())
}

fn list<T>(value: &Value, read: fn(&Value) -> T) -> Vec<T> {
    value
        .as_array()
        .unwrap_or_default()
        .iter()
        .map(read)
        .collect()
}

fn array<T>(items: &[T], write: fn(&T) -> Value) -> Value {
    Value::Array(items.iter().map(write).collect())
}

// ─── Context conditions and instinct stats ───────────────────────────────────

fn condition(value: &Value) -> ContextCondition {
    let (o, read_from) = members(value);
    ContextCondition {
        id: get_string(&o, "id").unwrap_or_default(),
        r#type: ContextConditionType::from(get_string(&o, "type").unwrap_or_default().as_str()),
        value: get_text(&o, "value").unwrap_or_default(),
        r#match: MatchMode::from(get_string(&o, "match").unwrap_or_default().as_str()),
        weight: get_number(&o, "weight"),
        description: get_text(&o, "description"),
        read_from,
    }
}

fn condition_value(c: &ContextCondition) -> Value {
    if let Some(raw) = raw_of(c, &c.read_from, condition) {
        return raw;
    }
    let was = condition(&Value::Object(c.read_from.clone()));
    let new = c.read_from.is_empty();
    merge(
        &c.read_from,
        vec![
            (
                "id",
                was.id == c.id,
                (!new || !c.id.is_empty()).then(|| string(&c.id)),
            ),
            (
                "type",
                was.r#type == c.r#type,
                Some(string(c.r#type.as_str())),
            ),
            ("value", was.value == c.value, Some(text(&c.value))),
            (
                "match",
                was.r#match == c.r#match,
                Some(string(c.r#match.as_str())),
            ),
            ("weight", was.weight == c.weight, c.weight.map(number)),
            (
                "description",
                was.description == c.description,
                c.description.as_ref().map(text),
            ),
        ],
    )
}

pub fn context_conditions(value: &Value) -> Vec<ContextCondition> {
    list(value, condition)
}

pub fn context_conditions_value(items: &[ContextCondition]) -> Value {
    array(items, condition_value)
}

pub fn instinct_stats(value: &Value) -> InstinctStats {
    let (o, read_from) = members(value);
    let field = |key| get_number(&o, key).unwrap_or_default();
    InstinctStats {
        times_suggested: field("timesSuggested"),
        times_applied: field("timesApplied"),
        times_failed: field("timesFailed"),
        success_rate: field("successRate"),
        average_execution_ms: field("averageExecutionMs"),
        first_applied_at: get_number(&o, "firstAppliedAt"),
        last_applied_at: get_number(&o, "lastAppliedAt"),
        read_from,
    }
}

pub fn instinct_stats_value(s: &InstinctStats) -> Value {
    if let Some(raw) = raw_of(s, &s.read_from, instinct_stats) {
        return raw;
    }
    let was = instinct_stats(&Value::Object(s.read_from.clone()));
    let n = |name, a: f64, b: f64| (name, a == b, Some(number(b)));
    let o = |name, a: Option<f64>, b: Option<f64>| (name, a == b, b.map(number));
    merge(
        &s.read_from,
        vec![
            n("timesSuggested", was.times_suggested, s.times_suggested),
            n("timesApplied", was.times_applied, s.times_applied),
            n("timesFailed", was.times_failed, s.times_failed),
            n("successRate", was.success_rate, s.success_rate),
            n(
                "averageExecutionMs",
                was.average_execution_ms,
                s.average_execution_ms,
            ),
            o("firstAppliedAt", was.first_applied_at, s.first_applied_at),
            o("lastAppliedAt", was.last_applied_at, s.last_applied_at),
        ],
    )
}

// ─── Error details ───────────────────────────────────────────────────────────

pub fn error_details(value: &Value) -> ErrorDetails {
    let (o, read_from) = members(value);
    ErrorDetails {
        code: get_string(&o, "code"),
        category: ErrorCategory::from(get_string(&o, "category").unwrap_or_default().as_str()),
        message: get_text(&o, "message").unwrap_or_default(),
        file: get_string(&o, "file"),
        line: get_number(&o, "line"),
        stack_trace: get_text(&o, "stackTrace"),
        suggested_fixes: o.get("suggestedFixes").map(|v| texts(Some(v))),
        read_from,
    }
}

pub fn error_details_value(e: &ErrorDetails) -> Value {
    if let Some(raw) = raw_of(e, &e.read_from, error_details) {
        return raw;
    }
    let was = error_details(&Value::Object(e.read_from.clone()));
    merge(
        &e.read_from,
        vec![
            ("code", was.code == e.code, e.code.as_deref().map(string)),
            (
                "category",
                was.category == e.category,
                Some(string(e.category.as_str())),
            ),
            ("message", was.message == e.message, Some(text(&e.message))),
            ("file", was.file == e.file, e.file.as_deref().map(string)),
            ("line", was.line == e.line, e.line.map(number)),
            (
                "stackTrace",
                was.stack_trace == e.stack_trace,
                e.stack_trace.as_ref().map(text),
            ),
            (
                "suggestedFixes",
                was.suggested_fixes == e.suggested_fixes,
                e.suggested_fixes.as_deref().map(text_array),
            ),
        ],
    )
}

// ─── Trajectory steps and outcome ────────────────────────────────────────────

fn step_result(value: Option<&Value>) -> TrajectoryStepResult {
    let Some(Value::Object(o)) = value else {
        return TrajectoryStepResult::Other { kind: None };
    };
    let object = |key| o.get(key).and_then(Value::as_object).cloned();
    match get_string(o, "kind").as_deref() {
        Some("success") => TrajectoryStepResult::Success {
            output: get_text(o, "output").unwrap_or_default(),
            data: object("data"),
        },
        Some("error") => TrajectoryStepResult::Error {
            error: Box::new(error_details(o.get("error").unwrap_or(&Value::Null))),
        },
        Some("cancelled") => TrajectoryStepResult::Cancelled {
            reason: get_text(o, "reason"),
        },
        Some("timeout") => TrajectoryStepResult::Timeout {
            limit_ms: get_number(o, "limitMs").unwrap_or_default(),
        },
        kind => TrajectoryStepResult::Other {
            kind: kind.map(str::to_owned),
        },
    }
}

fn step_result_value(result: &TrajectoryStepResult) -> Value {
    let mut out = Object::new();
    if let Some(kind) = result.kind() {
        out.insert("kind", string(kind));
    }
    match result {
        TrajectoryStepResult::Success { output, data } => {
            out.insert("output", text(output));
            if let Some(data) = data {
                out.insert("data", Value::Object(data.clone()));
            }
        }
        TrajectoryStepResult::Error { error } => {
            out.insert("error", error_details_value(error));
        }
        TrajectoryStepResult::Cancelled { reason } => {
            if let Some(reason) = reason {
                out.insert("reason", text(reason));
            }
        }
        TrajectoryStepResult::Timeout { limit_ms } => {
            out.insert("limitMs", number(*limit_ms));
        }
        TrajectoryStepResult::Other { .. } => {}
    }
    Value::Object(out)
}

fn step(value: &Value) -> TrajectoryStep {
    let (o, read_from) = members(value);
    TrajectoryStep {
        step_number: get_number(&o, "stepNumber").unwrap_or_default(),
        tool_name: get_string(&o, "toolName").unwrap_or_default(),
        input: o
            .get("input")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
        result: step_result(o.get("result")),
        timestamp: get_number(&o, "timestamp").unwrap_or_default(),
        duration_ms: get_number(&o, "durationMs").unwrap_or_default(),
        applied_instinct_id: get_string(&o, "appliedInstinctId"),
        context: o.get("context").and_then(Value::as_object).cloned(),
        read_from,
    }
}

fn step_value(s: &TrajectoryStep) -> Value {
    if let Some(raw) = raw_of(s, &s.read_from, step) {
        return raw;
    }
    let was = step(&Value::Object(s.read_from.clone()));
    let has_result = !matches!(s.result, TrajectoryStepResult::Other { kind: None });
    merge(
        &s.read_from,
        vec![
            (
                "stepNumber",
                was.step_number == s.step_number,
                Some(number(s.step_number)),
            ),
            (
                "toolName",
                was.tool_name == s.tool_name,
                Some(string(&s.tool_name)),
            ),
            (
                "input",
                was.input == s.input,
                Some(Value::Object(s.input.clone())),
            ),
            (
                "result",
                was.result == s.result,
                has_result.then(|| step_result_value(&s.result)),
            ),
            (
                "timestamp",
                was.timestamp == s.timestamp,
                Some(number(s.timestamp)),
            ),
            (
                "durationMs",
                was.duration_ms == s.duration_ms,
                Some(number(s.duration_ms)),
            ),
            (
                "appliedInstinctId",
                was.applied_instinct_id == s.applied_instinct_id,
                s.applied_instinct_id.as_deref().map(string),
            ),
            (
                "context",
                was.context == s.context,
                s.context.clone().map(Value::Object),
            ),
        ],
    )
}

pub fn trajectory_steps(value: &Value) -> Vec<TrajectoryStep> {
    list(value, step)
}

pub fn trajectory_steps_value(items: &[TrajectoryStep]) -> Value {
    array(items, step_value)
}

fn phase(value: &Value) -> TrajectoryPhaseReplay {
    let (o, read_from) = members(value);
    let required = |key| get_string(&o, key).unwrap_or_default();
    TrajectoryPhaseReplay {
        phase: required("phase"),
        role: required("role"),
        provider: required("provider"),
        model: get_string(&o, "model"),
        source: required("source"),
        status: get_string(&o, "status"),
        verifier_decision: get_string(&o, "verifierDecision"),
        phase_verdict: get_string(&o, "phaseVerdict"),
        phase_verdict_score: get_number(&o, "phaseVerdictScore"),
        retry_count: get_number(&o, "retryCount"),
        rollback_depth: get_number(&o, "rollbackDepth"),
        timestamp: get_number(&o, "timestamp").unwrap_or_default(),
        read_from,
    }
}

fn phase_value(p: &TrajectoryPhaseReplay) -> Value {
    if let Some(raw) = raw_of(p, &p.read_from, phase) {
        return raw;
    }
    let was = phase(&Value::Object(p.read_from.clone()));
    let s = |name, a: &String, b: &String| (name, a == b, Some(string(b)));
    let os =
        |name, a: &Option<String>, b: &Option<String>| (name, a == b, b.as_deref().map(string));
    let on = |name, a: Option<f64>, b: Option<f64>| (name, a == b, b.map(number));
    merge(
        &p.read_from,
        vec![
            s("phase", &was.phase, &p.phase),
            s("role", &was.role, &p.role),
            s("provider", &was.provider, &p.provider),
            os("model", &was.model, &p.model),
            s("source", &was.source, &p.source),
            os("status", &was.status, &p.status),
            os(
                "verifierDecision",
                &was.verifier_decision,
                &p.verifier_decision,
            ),
            os("phaseVerdict", &was.phase_verdict, &p.phase_verdict),
            on(
                "phaseVerdictScore",
                was.phase_verdict_score,
                p.phase_verdict_score,
            ),
            on("retryCount", was.retry_count, p.retry_count),
            on("rollbackDepth", was.rollback_depth, p.rollback_depth),
            (
                "timestamp",
                was.timestamp == p.timestamp,
                Some(number(p.timestamp)),
            ),
        ],
    )
}

fn replay_context(value: &Value) -> TrajectoryReplayContext {
    let (o, read_from) = members(value);
    TrajectoryReplayContext {
        project_world_fingerprint: get_string(&o, "projectWorldFingerprint"),
        project_world_summary: get_text(&o, "projectWorldSummary"),
        branch_summary: get_text(&o, "branchSummary"),
        verifier_summary: get_text(&o, "verifierSummary"),
        learned_insights: o.get("learnedInsights").map(|v| texts(Some(v))),
        phase_telemetry: o.get("phaseTelemetry").map(|v| list(v, phase)),
        read_from,
    }
}

fn replay_context_value(c: &TrajectoryReplayContext) -> Value {
    if let Some(raw) = raw_of(c, &c.read_from, replay_context) {
        return raw;
    }
    let was = replay_context(&Value::Object(c.read_from.clone()));
    let ot =
        |name, a: &Option<JsString>, b: &Option<JsString>| (name, a == b, b.as_ref().map(text));
    merge(
        &c.read_from,
        vec![
            (
                "projectWorldFingerprint",
                was.project_world_fingerprint == c.project_world_fingerprint,
                c.project_world_fingerprint.as_deref().map(string),
            ),
            ot(
                "projectWorldSummary",
                &was.project_world_summary,
                &c.project_world_summary,
            ),
            ot("branchSummary", &was.branch_summary, &c.branch_summary),
            ot(
                "verifierSummary",
                &was.verifier_summary,
                &c.verifier_summary,
            ),
            (
                "learnedInsights",
                was.learned_insights == c.learned_insights,
                c.learned_insights.as_deref().map(text_array),
            ),
            (
                "phaseTelemetry",
                was.phase_telemetry == c.phase_telemetry,
                c.phase_telemetry.as_deref().map(|p| array(p, phase_value)),
            ),
        ],
    )
}

pub fn trajectory_outcome(value: &Value) -> TrajectoryOutcome {
    let (o, read_from) = members(value);
    let field = |key| get_number(&o, key).unwrap_or_default();
    TrajectoryOutcome {
        success: get_bool(&o, "success").unwrap_or_default(),
        final_output: get_text(&o, "finalOutput"),
        total_steps: field("totalSteps"),
        had_errors: get_bool(&o, "hadErrors").unwrap_or_default(),
        error_count: field("errorCount"),
        duration_ms: field("durationMs"),
        completion_rate: field("completionRate"),
        replay_context: o.get("replayContext").map(replay_context),
        read_from,
    }
}

pub fn trajectory_outcome_value(t: &TrajectoryOutcome) -> Value {
    if let Some(raw) = raw_of(t, &t.read_from, trajectory_outcome) {
        return raw;
    }
    let was = trajectory_outcome(&Value::Object(t.read_from.clone()));
    let n = |name, a: f64, b: f64| (name, a == b, Some(number(b)));
    let b = |name, a: bool, b: bool| (name, a == b, Some(Value::Bool(b)));
    merge(
        &t.read_from,
        vec![
            b("success", was.success, t.success),
            (
                "finalOutput",
                was.final_output == t.final_output,
                t.final_output.as_ref().map(text),
            ),
            n("totalSteps", was.total_steps, t.total_steps),
            b("hadErrors", was.had_errors, t.had_errors),
            n("errorCount", was.error_count, t.error_count),
            n("durationMs", was.duration_ms, t.duration_ms),
            n("completionRate", was.completion_rate, t.completion_rate),
            (
                "replayContext",
                was.replay_context == t.replay_context,
                t.replay_context.as_ref().map(replay_context_value),
            ),
        ],
    )
}

// ─── Runtime artifact stats and verdict dimensions ───────────────────────────

fn evaluation(value: &Value) -> RuntimeArtifactEvaluationRecord {
    let (o, read_from) = members(value);
    RuntimeArtifactEvaluationRecord {
        verdict: get_string(&o, "verdict")
            .unwrap_or_default()
            .as_str()
            .into(),
        blocker: get_bool(&o, "blocker").unwrap_or_default(),
        timestamp: get_number(&o, "timestamp").unwrap_or_default(),
        read_from,
    }
}

fn evaluation_value(e: &RuntimeArtifactEvaluationRecord) -> Value {
    if let Some(raw) = raw_of(e, &e.read_from, evaluation) {
        return raw;
    }
    let was = evaluation(&Value::Object(e.read_from.clone()));
    merge(
        &e.read_from,
        vec![
            (
                "verdict",
                was.verdict == e.verdict,
                Some(string(e.verdict.as_str())),
            ),
            (
                "blocker",
                was.blocker == e.blocker,
                Some(Value::Bool(e.blocker)),
            ),
            (
                "timestamp",
                was.timestamp == e.timestamp,
                Some(number(e.timestamp)),
            ),
        ],
    )
}

pub fn artifact_stats(value: &Value) -> RuntimeArtifactStats {
    let (o, read_from) = members(value);
    let field = |key| get_number(&o, key).unwrap_or_default();
    RuntimeArtifactStats {
        shadow_sample_count: field("shadowSampleCount"),
        exposure_count: get_number(&o, "exposureCount"),
        exposed_clean_count: get_number(&o, "exposedCleanCount"),
        active_use_count: field("activeUseCount"),
        clean_count: field("cleanCount"),
        retry_count: field("retryCount"),
        failure_count: field("failureCount"),
        blocker_count: field("blockerCount"),
        harmful_count: field("harmfulCount"),
        last_verdict: get_string(&o, "lastVerdict").map(|v| v.as_str().into()),
        last_evaluated_at: get_number(&o, "lastEvaluatedAt"),
        last_failure_fingerprint: get_text(&o, "lastFailureFingerprint"),
        recent_evaluations: o
            .get("recentEvaluations")
            .map(|v| list(v, evaluation))
            .unwrap_or_default(),
        regression_fingerprints: o
            .get("regressionFingerprints")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
        read_from,
    }
}

pub fn artifact_stats_value(s: &RuntimeArtifactStats) -> Value {
    if let Some(raw) = raw_of(s, &s.read_from, artifact_stats) {
        return raw;
    }
    let was = artifact_stats(&Value::Object(s.read_from.clone()));
    let n = |name, a: f64, b: f64| (name, a == b, Some(number(b)));
    let on = |name, a: Option<f64>, b: Option<f64>| (name, a == b, b.map(number));
    merge(
        &s.read_from,
        vec![
            n(
                "shadowSampleCount",
                was.shadow_sample_count,
                s.shadow_sample_count,
            ),
            on("exposureCount", was.exposure_count, s.exposure_count),
            on(
                "exposedCleanCount",
                was.exposed_clean_count,
                s.exposed_clean_count,
            ),
            n("activeUseCount", was.active_use_count, s.active_use_count),
            n("cleanCount", was.clean_count, s.clean_count),
            n("retryCount", was.retry_count, s.retry_count),
            n("failureCount", was.failure_count, s.failure_count),
            n("blockerCount", was.blocker_count, s.blocker_count),
            n("harmfulCount", was.harmful_count, s.harmful_count),
            (
                "lastVerdict",
                was.last_verdict == s.last_verdict,
                s.last_verdict.as_ref().map(|v| string(v.as_str())),
            ),
            on(
                "lastEvaluatedAt",
                was.last_evaluated_at,
                s.last_evaluated_at,
            ),
            (
                "lastFailureFingerprint",
                was.last_failure_fingerprint == s.last_failure_fingerprint,
                s.last_failure_fingerprint.as_ref().map(text),
            ),
            (
                "recentEvaluations",
                was.recent_evaluations == s.recent_evaluations,
                Some(array(&s.recent_evaluations, evaluation_value)),
            ),
            (
                "regressionFingerprints",
                was.regression_fingerprints == s.regression_fingerprints,
                Some(Value::Object(s.regression_fingerprints.clone())),
            ),
        ],
    )
}

pub fn verdict_dimensions_value(d: &VerdictDimensions) -> Value {
    let mut out = Object::new();
    out.insert("efficiency", number(d.efficiency));
    out.insert("correctness", number(d.correctness));
    out.insert("quality", number(d.quality));
    out.insert("bestPractices", number(d.best_practices));
    if let Some(n) = d.innovation {
        out.insert("innovation", number(n));
    }
    if let Some(n) = d.maintainability {
        out.insert("maintainability", number(n));
    }
    Value::Object(out)
}
