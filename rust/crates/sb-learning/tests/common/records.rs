//! The records of the fixture, as the TypeScript shapes them, to and from the port's types.

use sb_contracts::learning::types::{
    ErrorPattern, Instinct, Observation, RuntimeArtifact, Trajectory, TrajectoryReplayCandidate,
    Verdict, VerdictDimensions,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_learning::learning::storage::json_records as json_of;

pub fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key).filter(|v| !matches!(v, Value::Null))
}

pub fn text(v: &Value, key: &str) -> Option<JsString> {
    get(v, key).and_then(Value::as_str).cloned()
}

pub fn string(v: &Value, key: &str) -> Option<String> {
    text(v, key).map(|s| s.to_string_lossy())
}

pub fn number(v: &Value, key: &str) -> Option<f64> {
    get(v, key).and_then(Value::as_number)
}

pub fn boolean(v: &Value, key: &str) -> Option<bool> {
    get(v, key).and_then(Value::as_bool)
}

pub fn list(v: &Value, key: &str) -> Vec<String> {
    json_of::strings(get(v, key))
}

fn must(v: &Value, key: &str) -> String {
    string(v, key).unwrap_or_default()
}

fn must_text(v: &Value, key: &str) -> JsString {
    text(v, key).unwrap_or_default()
}

fn must_number(v: &Value, key: &str) -> f64 {
    number(v, key).unwrap_or_default()
}

fn member<T>(v: &Value, key: &str, read: fn(&Value) -> T) -> T {
    read(v.get(key).unwrap_or(&Value::Null))
}

pub fn instinct(v: &Value) -> Instinct {
    Instinct {
        id: must(v, "id"),
        name: must_text(v, "name"),
        r#type: must(v, "type").as_str().into(),
        status: must(v, "status").as_str().into(),
        confidence: must_number(v, "confidence"),
        trigger_pattern: must_text(v, "triggerPattern"),
        action: must_text(v, "action"),
        context_conditions: member(v, "contextConditions", json_of::context_conditions),
        stats: member(v, "stats", json_of::instinct_stats),
        created_at: must_number(v, "createdAt"),
        updated_at: must_number(v, "updatedAt"),
        evolved_to: string(v, "evolvedTo"),
        source_trajectory_ids: list(v, "sourceTrajectoryIds"),
        tags: json_of::texts(get(v, "tags")),
        embedding: get(v, "embedding").map(json_of::numbers),
        bayesian_alpha: number(v, "bayesianAlpha"),
        bayesian_beta: number(v, "bayesianBeta"),
        cooling_started_at: number(v, "coolingStartedAt"),
        cooling_failures: number(v, "coolingFailures"),
        origin_session_id: string(v, "originSessionId"),
        origin_boot_count: number(v, "originBootCount"),
        cross_session_hit_count: number(v, "crossSessionHitCount"),
        migrated_at: number(v, "migratedAt"),
        factor_recency: None,
        factor_consistency: None,
        factor_scope_breadth: None,
        factor_user_validation: None,
        factor_cross_session: None,
        trust_level: string(v, "trustLevel").map(|s| s.as_str().into()),
        seed: boolean(v, "seed"),
        scope_type: string(v, "scopeType").map(|s| s.as_str().into()),
        user_id: string(v, "userId"),
    }
}

pub fn trajectory(v: &Value) -> Trajectory {
    Trajectory {
        id: must(v, "id"),
        session_id: must(v, "sessionId"),
        chat_id: string(v, "chatId"),
        task_run_id: string(v, "taskRunId"),
        user_id: string(v, "userId"),
        project_id: string(v, "projectId"),
        task_description: must_text(v, "taskDescription"),
        steps: member(v, "steps", json_of::trajectory_steps),
        outcome: member(v, "outcome", json_of::trajectory_outcome),
        applied_instinct_ids: list(v, "appliedInstinctIds"),
        created_at: must_number(v, "createdAt"),
        processed: boolean(v, "processed").unwrap_or_default(),
        processing_metadata: None,
    }
}

pub fn observation(v: &Value) -> Observation {
    Observation {
        id: must(v, "id"),
        r#type: must(v, "type").as_str().into(),
        session_id: must(v, "sessionId"),
        chat_id: None,
        tool_name: string(v, "toolName"),
        input: get(v, "input").and_then(|v| v.as_object().cloned()),
        output: text(v, "output"),
        success: boolean(v, "success"),
        error_details: get(v, "errorDetails").map(json_of::error_details),
        correction: text(v, "correction"),
        feedback: None,
        timestamp: must_number(v, "timestamp"),
        processed: boolean(v, "processed").unwrap_or_default(),
        trajectory_id: None,
    }
}

pub fn error_pattern(v: &Value) -> ErrorPattern {
    ErrorPattern {
        id: must(v, "id"),
        name: must_text(v, "name"),
        category: must(v, "category").as_str().into(),
        code_pattern: text(v, "codePattern"),
        message_pattern: must_text(v, "messagePattern"),
        stack_pattern: None,
        file_patterns: json_of::texts(get(v, "filePatterns")),
        tool_patterns: None,
        occurrence_count: must_number(v, "occurrenceCount"),
        solution_instinct_id: string(v, "solutionInstinctId"),
        first_seen: must_number(v, "firstSeen"),
        last_seen: must_number(v, "lastSeen"),
        average_resolution_ms: None,
        is_active: true,
    }
}

pub fn artifact(v: &Value) -> RuntimeArtifact {
    RuntimeArtifact {
        id: must(v, "id"),
        kind: must(v, "kind").as_str().into(),
        state: must(v, "state").as_str().into(),
        name: must_text(v, "name"),
        description: must_text(v, "description"),
        guidance: must_text(v, "guidance"),
        task_types: list(v, "taskTypes"),
        task_patterns: json_of::texts(get(v, "taskPatterns")),
        project_world_fingerprint: string(v, "projectWorldFingerprint"),
        required_tool_names: list(v, "requiredToolNames"),
        required_capabilities: list(v, "requiredCapabilities"),
        source_instinct_ids: list(v, "sourceInstinctIds"),
        source_trajectory_ids: list(v, "sourceTrajectoryIds"),
        stats: member(v, "stats", json_of::artifact_stats),
        shadow_activated_at: number(v, "shadowActivatedAt"),
        promoted_at: number(v, "promotedAt"),
        rejected_at: number(v, "rejectedAt"),
        retired_at: number(v, "retiredAt"),
        last_state_reason: text(v, "lastStateReason"),
        owner_scope: string(v, "ownerScope").map(|s| s.as_str().into()),
        owner_user_id: string(v, "ownerUserId"),
        source_evidence_at_close: get(v, "sourceEvidenceAtClose")
            .and_then(|v| v.as_object().cloned()),
        created_at: must_number(v, "createdAt"),
        updated_at: must_number(v, "updatedAt"),
    }
}

pub fn verdict(v: &Value) -> Verdict {
    let d = v.get("dimensions").cloned().unwrap_or_default();
    Verdict {
        id: must(v, "id"),
        trajectory_id: must(v, "trajectoryId"),
        judge_type: must(v, "judgeType").as_str().into(),
        judge_id: must(v, "judgeId"),
        score: must_number(v, "score"),
        dimensions: VerdictDimensions {
            efficiency: must_number(&d, "efficiency"),
            correctness: must_number(&d, "correctness"),
            quality: must_number(&d, "quality"),
            best_practices: must_number(&d, "bestPractices"),
            innovation: number(&d, "innovation"),
            maintainability: number(&d, "maintainability"),
        },
        feedback: text(v, "feedback"),
        created_at: must_number(v, "createdAt"),
        overrides: None,
    }
}

/// An object without the members that are `undefined` in the original.
pub struct Shape(Object);

impl Shape {
    pub fn new() -> Self {
        Shape(Object::new())
    }

    pub fn put(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.0.insert(key, value.into());
        self
    }

    pub fn maybe<T: Into<Value>>(self, key: &str, value: Option<T>) -> Self {
        match value {
            Some(value) => self.put(key, value),
            None => self,
        }
    }

    pub fn done(self) -> Value {
        Value::Object(self.0)
    }
}

fn s(text: &JsString) -> Value {
    Value::String(text.clone())
}

pub fn instinct_value(i: &Instinct) -> Value {
    Shape::new()
        .put("id", i.id.as_str())
        .put("name", s(&i.name))
        .put("type", i.r#type.as_str())
        .put("status", i.status.as_str())
        .put("confidence", i.confidence)
        .put("triggerPattern", s(&i.trigger_pattern))
        .put("action", s(&i.action))
        .put(
            "contextConditions",
            json_of::context_conditions_value(&i.context_conditions),
        )
        .put("stats", json_of::instinct_stats_value(&i.stats))
        .put("createdAt", i.created_at)
        .put("updatedAt", i.updated_at)
        .maybe("evolvedTo", i.evolved_to.as_deref())
        .put(
            "sourceTrajectoryIds",
            json_of::string_array(&i.source_trajectory_ids),
        )
        .put("tags", json_of::text_array(&i.tags))
        .maybe(
            "embedding",
            i.embedding.as_deref().map(json_of::number_array),
        )
        .maybe("bayesianAlpha", i.bayesian_alpha)
        .maybe("bayesianBeta", i.bayesian_beta)
        .maybe("coolingStartedAt", i.cooling_started_at)
        .maybe("coolingFailures", i.cooling_failures)
        .maybe("originSessionId", i.origin_session_id.as_deref())
        .maybe("originBootCount", i.origin_boot_count)
        .maybe("crossSessionHitCount", i.cross_session_hit_count)
        .maybe("migratedAt", i.migrated_at)
        .maybe("trustLevel", i.trust_level.as_ref().map(|t| t.as_str()))
        .maybe("seed", i.seed)
        .maybe("scopeType", i.scope_type.as_ref().map(|t| t.as_str()))
        .maybe("userId", i.user_id.as_deref())
        .done()
}

pub fn trajectory_value(t: &Trajectory) -> Value {
    Shape::new()
        .put("id", t.id.as_str())
        .put("sessionId", t.session_id.as_str())
        .maybe("chatId", t.chat_id.as_deref())
        .maybe("taskRunId", t.task_run_id.as_deref())
        .maybe("userId", t.user_id.as_deref())
        .maybe("projectId", t.project_id.as_deref())
        .put("taskDescription", s(&t.task_description))
        .put("steps", json_of::trajectory_steps_value(&t.steps))
        .put("outcome", json_of::trajectory_outcome_value(&t.outcome))
        .put(
            "appliedInstinctIds",
            json_of::string_array(&t.applied_instinct_ids),
        )
        .put("createdAt", t.created_at)
        .put("processed", t.processed)
        .done()
}

pub fn candidate_value(t: &TrajectoryReplayCandidate) -> Value {
    Shape::new()
        .put("id", t.id.as_str())
        .put("taskDescription", s(&t.task_description))
        .put("outcome", json_of::trajectory_outcome_value(&t.outcome))
        .put("createdAt", t.created_at)
        .done()
}

pub fn observation_value(o: &Observation) -> Value {
    Shape::new()
        .put("id", o.id.as_str())
        .put("type", o.r#type.as_str())
        .put("sessionId", o.session_id.as_str())
        .maybe("toolName", o.tool_name.as_deref())
        .maybe("input", o.input.clone().map(Value::Object))
        .maybe("output", o.output.as_ref().map(s))
        .maybe("success", o.success)
        .maybe(
            "errorDetails",
            o.error_details.as_ref().map(json_of::error_details_value),
        )
        .maybe("correction", o.correction.as_ref().map(s))
        .put("timestamp", o.timestamp)
        .put("processed", o.processed)
        .done()
}

pub fn artifact_value(a: &RuntimeArtifact) -> Value {
    Shape::new()
        .put("id", a.id.as_str())
        .put("kind", a.kind.as_str())
        .put("state", a.state.as_str())
        .put("name", s(&a.name))
        .put("description", s(&a.description))
        .put("guidance", s(&a.guidance))
        .put("taskTypes", json_of::string_array(&a.task_types))
        .put("taskPatterns", json_of::text_array(&a.task_patterns))
        .maybe(
            "projectWorldFingerprint",
            a.project_world_fingerprint.as_deref(),
        )
        .put(
            "requiredToolNames",
            json_of::string_array(&a.required_tool_names),
        )
        .put(
            "requiredCapabilities",
            json_of::string_array(&a.required_capabilities),
        )
        .put(
            "sourceInstinctIds",
            json_of::string_array(&a.source_instinct_ids),
        )
        .put(
            "sourceTrajectoryIds",
            json_of::string_array(&a.source_trajectory_ids),
        )
        .put("stats", json_of::artifact_stats_value(&a.stats))
        .maybe("shadowActivatedAt", a.shadow_activated_at)
        .maybe("promotedAt", a.promoted_at)
        .maybe("rejectedAt", a.rejected_at)
        .maybe("retiredAt", a.retired_at)
        .maybe("lastStateReason", a.last_state_reason.as_ref().map(s))
        .maybe("ownerScope", a.owner_scope.as_ref().map(|o| o.as_str()))
        .maybe("ownerUserId", a.owner_user_id.as_deref())
        .maybe(
            "sourceEvidenceAtClose",
            a.source_evidence_at_close.clone().map(Value::Object),
        )
        .put("createdAt", a.created_at)
        .put("updatedAt", a.updated_at)
        .done()
}
