//! The lower crates' records as `JSON.stringify` sees the original's objects: members in the
//! order the original's code puts them, an `undefined` member left out.

use sb_budget::budget::budget_types::{
    BudgetSnapshot, BudgetUsage, DailyHistoryEntry, UnifiedBudgetConfig,
};
use sb_contracts::agents::providers::provider_source_registry::ProviderOfficialSnapshot;
use sb_contracts::daemon::daemon_types::{ApprovalEntry, AuditEntry};
use sb_contracts::daemon::reporting::notification_types::{
    NotificationHistoryEntry, NotificationOutcome,
};
use sb_contracts::goals::types::GoalTree;
use sb_contracts::memory::manager::{DecayStats, MemoryHealth};
use sb_contracts::skills::types::SkillEntry;
use sb_daemon::daemon::deployment::deployment_types::ReadinessResult;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_learning::learning::storage::learning_storage::{
    HealthAggregates, InstinctPerformance, Intervention,
};
use sb_providers::agents::providers::provider_knowledge::{
    PROVIDER_WORKLOADS, ProviderIntelligenceSnapshot,
};
use sb_providers::agents::providers::selection::model_verdicts::VerdictRecord;
use sb_providers::agents::providers::selection::roster_view::{RosterCandidate, RosterView};
use sb_records::identity::identity_state::IdentityState;
use sb_records::metrics::metrics_types::{LifecycleData, MetricsAggregation};
use sb_values::common::capability_contract::BootReport;

use super::server_types::object;

fn texts<T: AsRef<str>>(items: &[T]) -> Value {
    Value::Array(items.iter().map(|t| Value::from(t.as_ref())).collect())
}

/// Inserts `name` when there is something to insert.
fn put<V: Into<Value>>(out: &mut Object, name: &str, value: Option<V>) {
    if let Some(value) = value {
        out.insert(name, value.into());
    }
}

fn or_null<V: Into<Value>>(value: Option<V>) -> Value {
    value.map_or(Value::Null, Into::into)
}

// --- budget ---

fn usage(u: &BudgetUsage) -> Value {
    object([
        ("usedUsd", u.used_usd.into()),
        ("limitUsd", u.limit_usd.into()),
        ("pct", u.pct.into()),
    ])
}

pub fn budget_snapshot(s: &BudgetSnapshot) -> Value {
    let mut out = Object::new();
    if let Some(e) = &s.estimates {
        out.insert(
            "estimates",
            object([
                ("kind", "estimate".into()),
                ("outstandingUsd", e.outstanding_usd.into()),
                ("reconciledUsd", e.reconciled_usd.into()),
                ("bySource", Value::Object(e.by_source.clone())),
                ("byAgent", Value::Object(e.by_agent.clone())),
            ]),
        );
    }
    out.insert(
        "global",
        object([
            ("daily", usage(&s.global.daily)),
            ("monthly", usage(&s.global.monthly)),
        ]),
    );
    out.insert(
        "breakdown",
        object([
            ("daemon", s.breakdown.daemon.into()),
            ("agents", s.breakdown.agents.into()),
            ("chat", s.breakdown.chat.into()),
            ("verification", s.breakdown.verification.into()),
        ]),
    );
    out.insert(
        "subLimitStatus",
        object([
            (
                "daemonExceeded",
                Value::Bool(s.sub_limit_status.daemon_exceeded),
            ),
            (
                "agentExceeded",
                Value::Object(s.sub_limit_status.agent_exceeded.clone()),
            ),
        ]),
    );
    Value::Object(out)
}

pub fn budget_config(c: &UnifiedBudgetConfig) -> Value {
    let mut out = Object::new();
    out.insert("dailyLimitUsd", c.daily_limit_usd);
    out.insert("monthlyLimitUsd", c.monthly_limit_usd);
    out.insert("warnPct", c.warn_pct);
    out.insert(
        "subLimits",
        object([
            ("daemonDailyUsd", c.sub_limits.daemon_daily_usd.into()),
            ("agentDefaultUsd", c.sub_limits.agent_default_usd.into()),
            ("verificationPct", c.sub_limits.verification_pct.into()),
        ]),
    );
    put(
        &mut out,
        "interactiveTokenBudget",
        c.interactive_token_budget,
    );
    put(&mut out, "taskReservationUsd", c.task_reservation_usd);
    Value::Object(out)
}

pub fn daily_history(entries: &[DailyHistoryEntry]) -> Value {
    Value::Array(
        entries
            .iter()
            .map(|e| {
                object([
                    ("date", e.date.clone().into()),
                    ("daemon", e.daemon.into()),
                    ("agents", e.agents.into()),
                    ("chat", e.chat.into()),
                    ("verification", e.verification.into()),
                    ("total", e.total.into()),
                ])
            })
            .collect(),
    )
}

// --- metrics and learning ---

pub fn aggregation(a: &MetricsAggregation) -> Object {
    let mut out = Object::new();
    out.insert("totalTasks", a.total_tasks);
    out.insert("successCount", a.success_count);
    out.insert("failureCount", a.failure_count);
    out.insert("partialCount", a.partial_count);
    out.insert("completionRate", a.completion_rate);
    out.insert("avgIterations", a.avg_iterations);
    out.insert("avgToolCalls", a.avg_tool_calls);
    out.insert("tasksWithInstincts", a.tasks_with_instincts);
    out.insert("instinctReusePct", a.instinct_reuse_pct);
    out.insert(
        "avgInstinctsPerInformedTask",
        a.avg_instincts_per_informed_task,
    );
    out
}

pub fn lifecycle(l: &LifecycleData) -> Value {
    let counts = &l.status_counts;
    let weeks = l.weekly_trends.iter().map(|w| {
        object([
            ("weekStart", w.week_start.into()),
            ("promoted", w.promoted.into()),
            ("deprecated", w.deprecated.into()),
            ("coolingStarted", w.cooling_started.into()),
            ("coolingRecovered", w.cooling_recovered.into()),
        ])
    });
    object([
        (
            "statusCounts",
            object([
                ("permanent", counts.permanent.into()),
                ("active", counts.active.into()),
                ("cooling", counts.cooling.into()),
                ("proposed", counts.proposed.into()),
                ("deprecated", counts.deprecated.into()),
            ]),
        ),
        ("weeklyTrends", Value::Array(weeks.collect())),
    ])
}

fn performers(list: &[InstinctPerformance]) -> Value {
    Value::Array(
        list.iter()
            .map(|p| {
                object([
                    ("id", p.id.clone().into()),
                    ("name", p.name.clone().into()),
                    ("confidence", p.confidence.into()),
                    ("status", p.status.clone().into()),
                ])
            })
            .collect(),
    )
}

pub fn health_aggregates(h: &HealthAggregates) -> Value {
    let summary = &h.instinct_summary;
    let feedback = h.feedback_counts.map(|f| {
        object([
            ("thumbs_up", f.thumbs_up.into()),
            ("thumbs_down", f.thumbs_down.into()),
            ("teaching", f.teaching.into()),
            ("correction", f.correction.into()),
        ])
    });
    let recent = h.recent_feedback.iter().map(|r| {
        object([
            ("id", r.id.clone().into()),
            ("type", r.r#type.clone().into()),
            ("content", or_null(r.content.clone())),
            ("createdAt", r.created_at.into()),
        ])
    });
    object([
        (
            "instinctSummary",
            object([
                ("total", summary.total.into()),
                ("active", or_null(summary.active)),
                ("deprecated", or_null(summary.deprecated)),
                ("permanent", or_null(summary.permanent)),
                ("proposed", or_null(summary.proposed)),
                ("avgConfidence", summary.avg_confidence.into()),
            ]),
        ),
        ("topPerformers", performers(&h.top_performers)),
        ("lowPerformers", performers(&h.low_performers)),
        ("feedbackCounts", or_null(feedback)),
        ("recentFeedback", Value::Array(recent.collect())),
    ])
}

pub fn interventions(list: &[Intervention]) -> Value {
    Value::Array(
        list.iter()
            .map(|i| {
                object([
                    ("id", i.id.clone().into()),
                    ("instinctId", i.instinct_id.clone().into()),
                    ("toolName", i.tool_name.clone().into()),
                    ("tier", i.tier.clone().into()),
                    ("actionTaken", i.action_taken.clone().into()),
                    ("userId", or_null(i.user_id.clone())),
                    ("createdAt", i.created_at.into()),
                ])
            })
            .collect(),
    )
}

// --- daemon ---

pub fn approval(e: &ApprovalEntry) -> Value {
    let mut out = Object::new();
    out.insert("id", e.id.clone());
    out.insert("toolName", e.tool_name.clone());
    out.insert("params", Value::Object(e.params.clone()));
    put(&mut out, "triggerName", e.trigger_name.clone());
    out.insert("status", e.status.as_str());
    out.insert("createdAt", e.created_at);
    put(&mut out, "decidedAt", e.decided_at);
    put(&mut out, "decidedBy", e.decided_by.clone());
    out.insert("expiresAt", e.expires_at);
    Value::Object(out)
}

pub fn audit(e: &AuditEntry) -> Value {
    let mut out = Object::new();
    out.insert("id", e.id);
    out.insert("toolName", e.tool_name.clone());
    put(&mut out, "paramsSummary", e.params_summary.clone());
    out.insert("decision", e.decision.clone());
    put(&mut out, "decidedBy", e.decided_by.clone());
    put(&mut out, "triggerName", e.trigger_name.clone());
    out.insert("timestamp", e.timestamp);
    Value::Object(out)
}

pub fn notification(e: &NotificationHistoryEntry) -> Value {
    object([
        ("id", e.id.into()),
        ("urgency", e.urgency.as_str().into()),
        ("title", e.title.clone().into()),
        ("message", e.message.clone().into()),
        ("deliveredTo", texts(&e.delivered_to)),
        ("createdAt", e.created_at.into()),
    ])
}

/// The members `...outcome` spreads.
pub fn outcome(out: &mut Object, o: &NotificationOutcome) {
    out.insert("deliveredTo", texts(&o.delivered_to));
    put(out, "missed", o.missed.clone());
}

// --- goals ---

/// `serializeGoalTree(tree)`.
pub fn goal_tree(tree: &GoalTree, completed: f64, total: f64, percentage: f64) -> Value {
    let mut nodes = Vec::new();
    let mut root_status = "pending";
    for (_, node) in tree.nodes.iter() {
        let mut out = Object::new();
        out.insert("id", node.id.to_string());
        out.insert("task", node.task.clone());
        out.insert("status", node.status.as_str());
        out.insert("depth", node.depth);
        out.insert(
            "dependsOn",
            Value::Array(
                node.depends_on
                    .iter()
                    .map(|d| Value::from(d.to_string()))
                    .collect(),
            ),
        );
        out.insert(
            "parentId",
            or_null(node.parent_id.as_ref().map(ToString::to_string)),
        );
        put(&mut out, "result", node.result.clone());
        put(&mut out, "error", node.error.clone());
        out.insert("startedAt", or_null(node.started_at));
        out.insert("completedAt", or_null(node.completed_at));
        out.insert("retryCount", node.retry_count.unwrap_or(0.0));
        if node.id == tree.root_id {
            root_status = node.status.as_str();
        }
        nodes.push(Value::Object(out));
    }
    object([
        ("rootId", tree.root_id.to_string().into()),
        ("sessionId", tree.session_id.clone().into()),
        ("taskDescription", tree.task_description.clone().into()),
        ("status", root_status.into()),
        ("nodeCount", (nodes.len() as f64).into()),
        ("completedCount", completed.into()),
        ("createdAt", tree.created_at.into()),
        ("nodes", Value::Array(nodes)),
        (
            "progress",
            object([
                ("completed", completed.into()),
                ("total", total.into()),
                ("percentage", percentage.into()),
            ]),
        ),
    ])
}

// --- identity and skills ---

pub fn identity(s: &IdentityState) -> Value {
    let mut out = Object::new();
    out.insert("agentUuid", s.agent_uuid.clone());
    out.insert("agentName", s.agent_name.clone());
    out.insert("firstBootTs", s.first_boot_ts);
    out.insert("bootCount", s.boot_count);
    out.insert("cumulativeUptimeMs", s.cumulative_uptime_ms);
    out.insert("lastActivityTs", s.last_activity_ts);
    out.insert("totalMessages", s.total_messages);
    out.insert("totalTasks", s.total_tasks);
    out.insert("projectContext", s.project_context.clone());
    out.insert("cleanShutdown", Value::Bool(s.clean_shutdown));
    put(
        &mut out,
        "previousSessionActivityTs",
        s.previous_session_activity_ts,
    );
    Value::Object(out)
}

pub fn skill_entry(entry: &SkillEntry) -> Value {
    let m = &entry.manifest;
    let mut manifest = Object::new();
    manifest.insert("name", m.name.clone());
    manifest.insert("version", m.version.clone());
    manifest.insert("description", m.description.clone());
    put(&mut manifest, "author", m.author.clone());
    put(&mut manifest, "homepage", m.homepage.clone());
    // `requires` and `capabilities` are the frontmatter's own values.
    if m.requires.is_some() {
        put(
            &mut manifest,
            "requires",
            m.read_from.get("requires").cloned(),
        );
    }
    if m.capabilities.is_some() {
        put(
            &mut manifest,
            "capabilities",
            m.read_from.get("capabilities").cloned(),
        );
    }
    put(
        &mut manifest,
        "inject",
        m.inject.as_ref().map(|i| i.as_str()),
    );
    if let Some(triggers) = &m.triggers {
        let triggers = triggers.iter().map(|t| Value::from(t.clone()));
        manifest.insert("triggers", Value::Array(triggers.collect()));
    }
    let mut out = Object::new();
    out.insert("manifest", Value::Object(manifest));
    out.insert("status", entry.status.as_str());
    out.insert("tier", entry.tier.as_str());
    out.insert("path", entry.path.clone());
    put(&mut out, "gateReason", entry.gate_reason.clone());
    put(&mut out, "injectWithheld", entry.inject_withheld.clone());
    put(&mut out, "body", entry.body.clone());
    Value::Object(out)
}

// --- providers ---

fn verdict(r: &VerdictRecord) -> Value {
    object([
        ("n", r.n.into()),
        ("successes", r.successes.into()),
        ("score", r.score.into()),
        ("label", r.label.as_str().into()),
    ])
}

fn kinds(list: &[(String, VerdictRecord)]) -> Value {
    let mut out = Object::new();
    for (kind, record) in list {
        out.insert(kind.as_str(), verdict(record));
    }
    Value::Object(out)
}

fn candidate(c: &RosterCandidate) -> Value {
    let mut out = Object::new();
    out.insert("seat", c.seat.clone());
    out.insert("model", c.model.clone());
    out.insert("state", c.state.clone());
    out.insert(
        "price",
        c.price.map_or_else(|| "unknown".into(), Value::from),
    );
    put(&mut out, "reason", c.reason.clone());
    put(&mut out, "failedCheck", c.failed_check.clone());
    put(
        &mut out,
        "responseFormat",
        c.response_format.map(Value::Bool),
    );
    put(&mut out, "probedAt", c.probed_at);
    put(&mut out, "nextAttemptAt", c.next_attempt_at);
    put(&mut out, "benchedUntil", c.benched_until);
    put(&mut out, "kinds", c.kinds.as_deref().map(kinds));
    put(&mut out, "pooled", c.pooled.as_ref().map(verdict));
    Value::Object(out)
}

pub fn roster(view: &RosterView) -> Value {
    let seats = view.seats.iter().map(|s| {
        object([
            ("seat", s.seat.clone().into()),
            ("configuredModel", s.configured_model.clone().into()),
            ("listed", Value::Bool(s.listed)),
        ])
    });
    let mut out = Object::new();
    out.insert("mode", view.mode.as_str());
    out.insert("priceCeiling", view.price_ceiling);
    out.insert("ceilingFrom", view.ceiling_from.as_str());
    out.insert("probesPerDay", view.probes_per_day);
    out.insert("probesLastDay", view.probes_last_day);
    out.insert("pins", texts(&view.pins));
    out.insert("seats", Value::Array(seats.collect()));
    out.insert(
        "candidates",
        Value::Array(view.candidates.iter().map(candidate).collect()),
    );
    if let Some(records) = &view.records {
        let records = records.iter().map(|r| {
            object([
                ("seat", r.seat.clone().into()),
                ("model", r.model.clone().into()),
                ("kinds", kinds(&r.kinds)),
                ("pooled", verdict(&r.pooled)),
            ])
        });
        out.insert("records", Value::Array(records.collect()));
    }
    Value::Object(out)
}

pub fn intelligence_snapshot(s: &ProviderIntelligenceSnapshot) -> Value {
    let mut scores = Object::new();
    for (workload, score) in PROVIDER_WORKLOADS.iter().zip(s.workload_scores) {
        scores.insert(workload.as_str(), score);
    }
    let mut economics = Object::new();
    put(
        &mut economics,
        "inputPricePerMillion",
        s.economics.input_price_per_million,
    );
    put(
        &mut economics,
        "outputPricePerMillion",
        s.economics.output_price_per_million,
    );
    let c = &s.capabilities;
    let mut out = Object::new();
    out.insert("providerName", s.provider_name.clone());
    out.insert("providerLabel", s.provider_label.clone());
    put(&mut out, "modelId", s.model_id.clone());
    out.insert("contextWindow", s.context_window);
    out.insert("maxMessages", s.max_messages);
    out.insert("strengths", texts(&s.strengths));
    out.insert("limitations", texts(&s.limitations));
    out.insert("behavioralHints", texts(&s.behavioral_hints));
    out.insert("featureTags", texts(&s.feature_tags));
    out.insert("workloadScores", Value::Object(scores));
    out.insert("economics", Value::Object(economics));
    out.insert(
        "capabilities",
        object([
            ("supportsVision", Value::Bool(c.supports_vision)),
            ("supportsThinking", Value::Bool(c.supports_thinking)),
            ("supportsToolCalling", Value::Bool(c.supports_tool_calling)),
            ("supportsStreaming", Value::Bool(c.supports_streaming)),
        ]),
    );
    Value::Object(out)
}

pub fn official_snapshot(s: &ProviderOfficialSnapshot) -> Value {
    let signals = s.signals.iter().map(|signal| {
        object([
            ("kind", signal.kind.as_str().into()),
            ("title", signal.title.clone().into()),
            ("value", signal.value.clone().into()),
            ("url", signal.url.clone().into()),
            ("sourceLabel", signal.source_label.clone().into()),
            ("tags", texts(&signal.tags)),
        ])
    });
    object([
        ("provider", s.provider.clone().into()),
        ("lastUpdated", s.last_updated.into()),
        ("sourceUrls", texts(&s.source_urls)),
        ("signals", Value::Array(signals.collect())),
        ("featureTags", texts(&s.feature_tags)),
    ])
}

// --- boot report ---

pub fn boot_report(report: &BootReport) -> Value {
    let stages = report.stages.iter().map(|stage| {
        let mut out = Object::new();
        out.insert("id", stage.id.as_str());
        out.insert("label", stage.label.clone());
        out.insert("status", stage.status.as_str());
        out.insert("detail", stage.detail.clone());
        put(&mut out, "notices", stage.notices.as_deref().map(texts));
        Value::Object(out)
    });
    let capabilities = report.capabilities.iter().map(|c| {
        object([
            ("id", c.id.clone().into()),
            ("name", c.name.clone().into()),
            ("area", c.area.clone().into()),
            ("tier", c.tier.as_str().into()),
            ("status", c.status.as_str().into()),
            ("truth", c.truth.as_str().into()),
            ("detail", c.detail.clone().into()),
            ("defaultSurface", Value::Bool(c.default_surface)),
        ])
    });
    let golden = &report.golden_path;
    object([
        ("generatedAt", report.generated_at.clone().into()),
        ("channelType", report.channel_type.clone().into()),
        ("stages", Value::Array(stages.collect())),
        ("capabilities", Value::Array(capabilities.collect())),
        (
            "goldenPath",
            object([
                ("channels", texts(&golden.channels)),
                ("recommendedPreset", golden.recommended_preset.into()),
                ("protectedWorkflows", texts(&golden.protected_workflows)),
            ]),
        ),
        ("startupNotices", texts(&report.startup_notices)),
    ])
}

// --- readiness, memory, logs ---

pub fn readiness(r: &ReadinessResult) -> Object {
    let mut out = Object::new();
    out.insert("ready", Value::Bool(r.ready));
    put(&mut out, "reason", r.reason.clone());
    out.insert("testPassed", Value::Bool(r.test_passed));
    out.insert("gitClean", Value::Bool(r.git_clean));
    out.insert("branchMatch", Value::Bool(r.branch_match));
    out.insert("timestamp", r.timestamp);
    out.insert("cached", Value::Bool(r.cached));
    out
}

pub fn memory_health(h: &MemoryHealth) -> Value {
    object([
        ("healthy", Value::Bool(h.healthy)),
        ("issues", texts_js(&h.issues)),
        ("storageUsagePercent", h.storage_usage_percent.into()),
        ("indexHealth", h.index_health.as_str().into()),
    ])
}

fn texts_js(items: &[JsString]) -> Value {
    Value::Array(items.iter().map(|t| Value::from(t.clone())).collect())
}

pub fn decay_stats(d: &DecayStats) -> Value {
    let mut tiers = Object::new();
    for (name, tier) in &d.tiers {
        tiers.insert(
            name.as_str(),
            object([
                ("entries", tier.entries.into()),
                ("avgScore", tier.avg_score.into()),
                ("atFloor", tier.at_floor.into()),
                ("lambda", tier.lambda.into()),
            ]),
        );
    }
    object([
        ("enabled", Value::Bool(d.enabled)),
        ("tiers", Value::Object(tiers)),
        ("exemptDomains", texts(&d.exempt_domains)),
        ("totalExempt", d.total_exempt.into()),
    ])
}
