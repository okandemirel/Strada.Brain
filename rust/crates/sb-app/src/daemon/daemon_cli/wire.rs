//! The shapes of the dashboard's answers, and how a parsed answer is read.

use sb_js::json::{Object, Value};
use sb_js::zod::{
    Schema, array, boolean, discriminated_union, enumeration, literal, loose_object, number,
    object, record, string, union, unknown,
};

/// GET /api/daemon/jobs/:id.
pub fn job() -> Schema {
    object([
        ("id", string()),
        ("kind", string()),
        ("state", enumeration(["running", "done", "failed"])),
        ("startedAt", number()),
        ("finishedAt", number().optional()),
        ("result", unknown().optional()),
        ("error", string().optional()),
    ])
}

/// A job start's 202 answer, and the 409 that names the one already running.
pub fn job_started() -> Schema {
    loose_object([("jobId", string())])
}

pub fn status() -> Schema {
    loose_object([("status", string())])
}

pub fn digest_send() -> Schema {
    loose_object([("status", string()), ("reason", string().optional())])
}

pub fn notify() -> Schema {
    loose_object([
        ("status", string()),
        ("deliveredTo", array(string()).optional()),
        ("missed", string().optional()),
    ])
}

pub fn trigger_fire() -> Schema {
    discriminated_union(
        "status",
        [
            loose_object([("status", literal("submitted")), ("taskId", string())]),
            loose_object([("status", literal("approval"))]),
            loose_object([("status", literal("refused")), ("reason", string())]),
            loose_object([("status", literal("not_found"))]),
        ],
    )
}

/// `{ enabled: false, reason }`, or `{ enabled: true, ... }`.
fn or_reason(enabled: Schema) -> Schema {
    union([
        object([("enabled", literal(false)), ("reason", string())]),
        enabled,
    ])
}

/// `{ enabled: false }`, or the answer.
fn or_off(answer: Schema) -> Schema {
    union([object([("enabled", literal(false))]), answer])
}

pub fn audit() -> Schema {
    or_reason(object([
        ("enabled", literal(true)),
        (
            "entries",
            array(object([
                ("timestamp", number()),
                ("toolName", string()),
                ("decision", string()),
                ("decidedBy", string().nullable().optional()),
                ("triggerName", string().nullable().optional()),
            ])),
        ),
    ]))
}

pub fn notifications() -> Schema {
    or_reason(object([
        ("enabled", literal(true)),
        (
            "entries",
            array(object([
                ("urgency", string()),
                ("title", string()),
                (
                    "deliveredTo",
                    array(string()).default_value(Value::Array(Vec::new())),
                ),
                ("createdAt", number()),
            ])),
        ),
    ]))
}

pub fn digest_preview() -> Schema {
    or_reason(object([("enabled", literal(true)), ("markdown", string())]))
}

pub fn consolidation_preview() -> Schema {
    or_off(object([
        ("enabled", literal(true)),
        (
            "clusters",
            array(object([
                ("seedId", string()),
                ("memberIds", array(string())),
                ("avgSimilarity", number()),
                ("tier", string()),
            ])),
        ),
        ("estimatedCostPerCluster", number()),
        ("totalEstimatedCost", number()),
    ]))
}

pub fn consolidation_run() -> Schema {
    object([
        ("status", string()),
        ("processed", number()),
        ("remaining", number()),
        ("clustersFound", number()),
        ("costUsd", number()),
    ])
}

pub fn deploy_check() -> Schema {
    or_off(object([
        ("ready", boolean()),
        ("reason", string().nullable().optional()),
        ("testPassed", boolean()),
        ("gitClean", boolean()),
        ("branchMatch", boolean()),
        ("proposed", boolean().optional()),
        ("proposalRefused", string().optional()),
    ]))
}

pub fn daemon_status() -> Schema {
    object([
        ("running", boolean()),
        ("configured", boolean().optional()),
        ("intervalMs", number().optional()),
        (
            "triggers",
            array(object([
                ("name", string()),
                ("type", string()),
                ("state", string()),
                ("circuitState", string().optional()),
                ("nextRun", string().nullable().optional()),
            ]))
            .default_value(Value::Array(Vec::new())),
        ),
        (
            "budget",
            object([
                ("usedUsd", number()),
                ("limitUsd", number()),
                ("pct", number()),
            ])
            .optional(),
        ),
        (
            "approvalQueue",
            array(unknown()).default_value(Value::Array(Vec::new())),
        ),
    ])
}

pub fn config() -> Schema {
    object([("config", record(string(), unknown()))])
}

pub fn maintenance() -> Schema {
    object([(
        "decay",
        object([
            ("enabled", boolean()),
            (
                "tiers",
                record(
                    string(),
                    object([
                        ("entries", number()),
                        ("avgScore", number()),
                        ("atFloor", number()),
                        ("lambda", number()),
                    ]),
                ),
            ),
            (
                "exemptDomains",
                array(string()).default_value(Value::Array(Vec::new())),
            ),
            ("totalExempt", number().default_value(0.0)),
        ]),
    )])
}

pub fn chain_resilience() -> Schema {
    object([
        (
            "chains",
            array(object([
                ("name", string()),
                ("steps", number()),
                ("rollbackCapable", boolean()),
                ("parallelCapable", boolean()),
                ("successRate", number()),
                ("occurrences", number()),
            ]))
            .default_value(Value::Array(Vec::new())),
        ),
        (
            "config",
            object([
                ("rollbackEnabled", boolean()),
                ("parallelEnabled", boolean()),
                ("maxParallelBranches", number()),
                ("compensationTimeoutMs", number()),
            ]),
        ),
    ])
}

pub fn agents() -> Schema {
    or_off(object([
        ("enabled", literal(true)),
        (
            "agents",
            array(loose_object([
                ("id", string()),
                ("key", string().default_value("")),
                ("channelType", string()),
                ("chatId", string()),
                ("status", string()),
                ("createdAt", number()),
                ("lastActivity", number()),
                ("budgetCapUsd", number()),
                ("memoryEntryCount", number()),
                ("budgetUsed", number().default_value(0.0)),
            ]))
            .default_value(Value::Array(Vec::new())),
        ),
    ]))
}

pub fn delegations() -> Schema {
    or_off(object([
        ("enabled", literal(true)),
        (
            "active",
            array(object([
                ("subAgentId", string()),
                ("type", string()),
                ("startedAt", number()),
                ("elapsedMs", number().optional()),
            ]))
            .default_value(Value::Array(Vec::new())),
        ),
        (
            "history",
            array(loose_object([
                ("id", number()),
                ("parentAgentId", string()),
                ("type", string()),
                ("tier", string()),
                ("model", string()),
                ("durationMs", number().nullable().optional()),
                ("costUsd", number().nullable().optional()),
                ("status", string()),
            ]))
            .default_value(Value::Array(Vec::new())),
        ),
        (
            "stats",
            array(object([
                ("type", string()),
                ("count", number()),
                ("avgDurationMs", number()),
                ("avgCostUsd", number()),
                ("successRate", number()),
                ("tierBreakdown", record(string(), number())),
            ]))
            .default_value(Value::Array(Vec::new())),
        ),
    ]))
}

pub fn consolidation() -> Schema {
    or_off(object([
        ("enabled", literal(true)),
        (
            "perTier",
            record(
                string(),
                object([
                    ("clustered", number()),
                    ("pending", number()),
                    ("total", number()),
                ]),
            ),
        ),
        ("lifetimeSavings", number()),
        ("totalRuns", number()),
        ("totalCostUsd", number()),
    ]))
}

pub fn deployment() -> Schema {
    or_off(object([
        ("enabled", literal(true)),
        (
            "stats",
            object([
                ("totalDeployments", number()),
                ("successful", number()),
                ("failed", number()),
                ("lastDeployment", unknown().optional()),
                ("circuitBreakerState", string()),
            ]),
        ),
        (
            "history",
            array(loose_object([
                ("proposedAt", number()),
                ("status", string()),
                ("duration", number().nullable().optional()),
                ("approvedBy", string().nullable().optional()),
            ]))
            .default_value(Value::Array(Vec::new())),
        ),
    ]))
}

/// A string member of a parsed answer, as it is written out.
pub fn text(value: &Value, key: &str) -> String {
    maybe_text(value, key).unwrap_or_default()
}

/// A member that is a string; `None` when it is absent or `null`.
pub fn maybe_text(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
}

pub fn maybe_number(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(Value::as_number)
}

pub fn number_of(value: &Value, key: &str) -> f64 {
    maybe_number(value, key).unwrap_or(f64::NAN)
}

pub fn is_true(value: &Value, key: &str) -> bool {
    value.get(key) == Some(&Value::Bool(true))
}

pub fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(Value::as_array).unwrap_or_default()
}

pub fn members<'a>(value: &'a Value, key: &str) -> Option<&'a Object> {
    match value.get(key) {
        Some(Value::Object(object)) => Some(object),
        _ => None,
    }
}

/// An object literal.
pub fn object_of<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Object(entries.into_iter().collect())
}
