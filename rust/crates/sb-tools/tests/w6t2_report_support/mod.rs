//! The recorded world of `fixtures/sb-tools/W6-TOOL2/git-report/report-world.ts`: mocked
//! collaborators, a pinned clock, a run of calls, and what was answered, asked of the
//! collaborators and logged.

// Test code may unwrap, and not every test file uses every helper.
#![allow(clippy::unwrap_used, clippy::unimplemented, dead_code)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, SoulLoaderLike, SoulLoaderWithPersistence, ToolContext, ToolExecutionResult,
    UserProfileStoreLike,
};
use sb_contracts::daemon::daemon_types::{DaemonBudgetUsage, DaemonStatusSnapshot};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_learning::learning::storage::learning_storage::LearningStats;
use sb_log::logger::MetaValue;
use sb_records::dashboard::metrics::{DashboardSnapshot, MemoryStats, TotalTokens};
use sb_records::identity::identity_state::IdentityState;
use sb_records::metrics::metrics_types::MetricsAggregation;
use sb_tools::agents::tools::agent_status::{AgentStatusTool, SnapshotSource};
use sb_tools::agents::tools::create_personality::CreatePersonalityTool;
use sb_tools::agents::tools::introspection_helpers::{
    build_section, check_tool_rate_limit, reset_rate_limits, set_introspection_clock,
    unavailable_section,
};
use sb_tools::agents::tools::learning_stats::{
    AggregationSource, LearningStatsSource, LearningStatsTool,
};
use sb_tools::agents::tools::switch_personality::SwitchPersonalityTool;

use super::w6t2_git_support::{encode_result, get, get_bool, get_str, items, object, text};

pub type Log = Rc<RefCell<Vec<Value>>>;

fn note(log: &Log, call: Vec<Value>) {
    log.borrow_mut().push(Value::Array(call));
}

/// `answer.throws`, else `answer.value`.
fn settle(answer: &Value) -> Result<Option<Value>, AppError> {
    if let Some(message) = get_str(answer, "throws") {
        return Err(AppError::new(message));
    }
    Ok(get(answer, "value").cloned())
}

fn num(value: &Value, name: &str) -> f64 {
    match get(value, name) {
        Some(Value::Number(n)) => *n,
        _ => 0.0,
    }
}

fn present(value: Option<Value>) -> Option<Value> {
    value.filter(|v| !matches!(v, Value::Null | Value::Undefined))
}

fn strings(value: Option<&Value>) -> Vec<String> {
    items(value)
        .iter()
        .map(super::w6t2_git_support::string_of)
        .collect()
}

pub struct Metrics {
    snapshot: Value,
    log: Log,
}

impl SnapshotSource for Metrics {
    fn get_snapshot(
        &self,
        memory_stats: Option<MemoryStats>,
    ) -> Result<DashboardSnapshot, AppError> {
        let memory = memory_stats.map_or(Value::Null, |m| {
            object(vec![
                ("totalEntries", Value::Number(m.total_entries)),
                ("hasAnalysisCache", Value::Bool(m.has_analysis_cache)),
            ])
        });
        note(&self.log, vec![text("getSnapshot"), memory]);
        Ok(DashboardSnapshot {
            uptime: num(&self.snapshot, "uptime"),
            total_messages: num(&self.snapshot, "totalMessages"),
            total_tokens: TotalTokens {
                input: 0.0,
                output: 0.0,
            },
            active_sessions: num(&self.snapshot, "activeSessions"),
            recent_token_usage: Vec::new(),
            tool_call_counts: Object::new(),
            tool_error_counts: Object::new(),
            recent_tool_errors: Vec::new(),
            provider_name: "invented".to_owned(),
            memory_stats,
            read_only_mode: get_bool(&self.snapshot, "readOnlyMode"),
            security_stats: None,
        })
    }
}

fn identity(value: &Value) -> IdentityState {
    IdentityState {
        agent_uuid: "550e8400-e29b-41d4-a716-446655440000".to_owned(),
        agent_name: get_str(value, "agentName").unwrap(),
        first_boot_ts: num(value, "firstBootTs"),
        boot_count: num(value, "bootCount"),
        cumulative_uptime_ms: num(value, "cumulativeUptimeMs"),
        last_activity_ts: 0.0,
        total_messages: num(value, "totalMessages"),
        total_tasks: num(value, "totalTasks"),
        project_context: JsString::from(""),
        clean_shutdown: true,
        previous_session_activity_ts: None,
    }
}

fn daemon(value: &Value) -> DaemonStatusSnapshot {
    let budget = get(value, "budgetUsage").unwrap();
    DaemonStatusSnapshot {
        running: get_bool(value, "running"),
        interval_ms: num(value, "intervalMs"),
        trigger_count: num(value, "triggerCount"),
        // A tick that is no date is written as `{"$js":"NaN"}`.
        last_tick: match get(value, "lastTick") {
            None | Some(Value::Null) => None,
            Some(tick) => Some(sb_replay::to_number(tick)),
        },
        budget_usage: DaemonBudgetUsage {
            used_usd: num(budget, "usedUsd"),
            limit_usd: match get(budget, "limitUsd") {
                Some(Value::Number(n)) => Some(*n),
                _ => None,
            },
            pct: num(budget, "pct"),
        },
    }
}

pub fn agent_status(status: &Value, log: &Log) -> AgentStatusTool {
    let metrics = Rc::new(Metrics {
        snapshot: get(status, "snapshot").unwrap().clone(),
        log: log.clone(),
    });
    let count = num(status, "count");
    let names = strings(get(status, "names"));
    let (count_log, names_log) = (log.clone(), log.clone());
    let memory = get(status, "memory").cloned().map(|answer| {
        let log = log.clone();
        Box::new(move || {
            note(&log, vec![text("memory")]);
            Ok(present(settle(&answer)?).map(|m| MemoryStats {
                total_entries: num(&m, "totalEntries"),
                has_analysis_cache: get_bool(&m, "hasAnalysisCache"),
            }))
        }) as Box<dyn Fn() -> Result<Option<MemoryStats>, AppError>>
    });
    let identity_state = get(status, "identity").cloned().map(|answer| {
        let log = log.clone();
        Box::new(move || {
            note(&log, vec![text("identity")]);
            Ok(present(settle(&answer)?).map(|v| identity(&v)))
        }) as Box<dyn Fn() -> Result<Option<IdentityState>, AppError>>
    });
    let daemon_status = get(status, "daemon").cloned().map(|answer| {
        let log = log.clone();
        Box::new(move || {
            note(&log, vec![text("daemon")]);
            Ok(present(settle(&answer)?).map(|v| daemon(&v)))
        }) as Box<dyn Fn() -> Result<Option<DaemonStatusSnapshot>, AppError>>
    });
    AgentStatusTool::new(
        metrics,
        Box::new(move || {
            note(&count_log, vec![text("count")]);
            Ok(count)
        }),
        Box::new(move || {
            note(&names_log, vec![text("names")]);
            Ok(names.clone())
        }),
        memory,
        identity_state,
        daemon_status,
    )
}

struct Learning {
    answer: Value,
    log: Log,
}

impl LearningStatsSource for Learning {
    fn get_stats(&self) -> Result<LearningStats, AppError> {
        note(&self.log, vec![text("getStats")]);
        let v = settle(&self.answer)?.unwrap();
        Ok(LearningStats {
            instinct_count: num(&v, "instinctCount"),
            active_instinct_count: num(&v, "activeInstinctCount"),
            trajectory_count: num(&v, "trajectoryCount"),
            error_pattern_count: num(&v, "errorPatternCount"),
            observation_count: num(&v, "observationCount"),
            unprocessed_observation_count: num(&v, "unprocessedObservationCount"),
            runtime_artifact_count: num(&v, "runtimeArtifactCount"),
            active_runtime_artifact_count: num(&v, "activeRuntimeArtifactCount"),
        })
    }
}

impl AggregationSource for Learning {
    fn get_aggregation(&self) -> Result<MetricsAggregation, AppError> {
        note(
            &self.log,
            vec![text("getAggregation"), Value::Object(Object::new())],
        );
        let v = settle(&self.answer)?.unwrap();
        Ok(MetricsAggregation {
            total_tasks: num(&v, "totalTasks"),
            success_count: num(&v, "successCount"),
            failure_count: num(&v, "failureCount"),
            partial_count: num(&v, "partialCount"),
            completion_rate: num(&v, "completionRate"),
            avg_iterations: num(&v, "avgIterations"),
            avg_tool_calls: num(&v, "avgToolCalls"),
            tasks_with_instincts: 0.0,
            instinct_reuse_pct: num(&v, "instinctReusePct"),
            avg_instincts_per_informed_task: 0.0,
            lifecycle: None,
        })
    }
}

pub fn learning_stats(learning: &Value, log: &Log) -> LearningStatsTool {
    let source = |name: &str| {
        get(learning, name).map(|answer| {
            Rc::new(Learning {
                answer: answer.clone(),
                log: log.clone(),
            })
        })
    };
    LearningStatsTool::new(
        source("stats").map(|s| s as Rc<dyn LearningStatsSource>),
        source("aggregation").map(|s| s as Rc<dyn AggregationSource>),
    )
}

pub struct Loader {
    script: Value,
    log: Log,
}

impl Loader {
    fn answer(&self, name: &str) -> Result<Option<Value>, AppError> {
        match get(&self.script, name) {
            Some(answer) => Ok(present(settle(answer)?)),
            None => Ok(None),
        }
    }
}

impl SoulLoaderLike for Loader {
    fn get_profiles(&self) -> Result<Vec<String>, AppError> {
        note(&self.log, vec![text("getProfiles")]);
        Ok(strings(self.answer("profiles")?.as_ref()))
    }

    fn persistence(self: Rc<Self>) -> Option<Rc<dyn SoulLoaderWithPersistence>> {
        if get_bool(&self.script, "full") {
            Some(self)
        } else {
            None
        }
    }
}

#[async_trait::async_trait(?Send)]
impl SoulLoaderWithPersistence for Loader {
    async fn save_profile(&self, name: &str, content: JsString) -> Result<bool, AppError> {
        note(
            &self.log,
            vec![text("saveProfile"), text(name), Value::String(content)],
        );
        Ok(self.answer("save")? == Some(Value::Bool(true)))
    }

    async fn get_profile_content(&self, name: &str) -> Result<Option<JsString>, AppError> {
        note(&self.log, vec![text("getProfileContent"), text(name)]);
        Ok(self.answer("content")?.map(|v| match &v {
            Value::String(s) => s.clone(),
            other => panic!("content is {other:?}"),
        }))
    }
}

struct Store {
    script: Value,
    log: Log,
}

impl UserProfileStoreLike for Store {
    fn set_active_persona(&self, chat_id: &str, persona: &str) -> Result<(), AppError> {
        note(
            &self.log,
            vec![text("setActivePersona"), text(chat_id), text(persona)],
        );
        settle(&self.script).map(drop)
    }
}

pub fn personality(script: &Value, log: &Log) -> (Box<dyn IToolBase>, ToolContext) {
    let loader = get(script, "loader").map(|loader| {
        Rc::new(Loader {
            script: loader.clone(),
            log: log.clone(),
        }) as Rc<dyn SoulLoaderLike>
    });
    let store = get(script, "store").map(|store| {
        Rc::new(Store {
            script: store.clone(),
            log: log.clone(),
        }) as Rc<dyn UserProfileStoreLike>
    });
    let context = ToolContext {
        project_path: "/w6/project".to_owned(),
        working_directory: "/w6/project".to_owned(),
        user_id: get_str(script, "userId"),
        chat_id: get_str(script, "chatId"),
        soul_loader: loader,
        user_profile_store: store,
        ..ToolContext::default()
    };
    let tool: Box<dyn IToolBase> = match get_str(script, "tool").unwrap().as_str() {
        "switch_personality" => Box::new(SwitchPersonalityTool),
        _ => Box::new(CreatePersonalityTool),
    };
    (tool, context)
}

/// The logger the personality tools ask for.
pub fn start_logger() {
    static DIR: std::sync::OnceLock<sb_replay::TempDir> = std::sync::OnceLock::new();
    let dir = DIR.get_or_init(|| sb_replay::TempDir::new().unwrap());
    let _ = sb_log::create_logger("info", &dir.join("w6t2.log"));
}

fn plain(value: &MetaValue) -> Value {
    match value {
        MetaValue::Data(value) => value.clone(),
        MetaValue::Error(error) => object(vec![
            ("name", Value::String(error.name.clone())),
            ("message", Value::String(error.message.clone())),
        ]),
        other => panic!("meta {other:?}"),
    }
}

/// What the ring buffer holds of `[level, message, meta]`.
fn logged(entry: &sb_log::logger::LogEntry) -> Value {
    object(vec![
        ("level", text(format!("{:?}", entry.level).to_lowercase())),
        ("message", Value::String(entry.message.clone())),
        (
            "meta",
            entry.meta.clone().map_or(Value::Null, Value::Object),
        ),
    ])
}

fn settled(outcome: Result<ToolExecutionResult, AppError>) -> Value {
    match outcome {
        Ok(result) => encode_result(&result),
        Err(error) => object(vec![(
            "threw",
            object(vec![
                ("name", text(&error.name)),
                ("message", text(&error.message)),
            ]),
        )]),
    }
}

/// Runs one recorded report case: the answers, and the calls made of the collaborators; the
/// lines logged are compared apart.
pub async fn run_report_scenario(scenario: Value) -> (Vec<Value>, Vec<Value>) {
    start_logger();
    reset_rate_limits();
    let log = Log::default();
    let (tool, context): (Box<dyn IToolBase>, ToolContext) =
        if let Some(status) = get(&scenario, "status") {
            (Box::new(agent_status(status, &log)), ToolContext::default())
        } else if let Some(learning) = get(&scenario, "learning") {
            (
                Box::new(learning_stats(learning, &log)),
                ToolContext::default(),
            )
        } else {
            personality(get(&scenario, "personality").unwrap(), &log)
        };
    let clocks = items(get(&scenario, "now"));
    let mut clock = 1_700_000_000_000.0;
    let mut results = Vec::new();
    for (at, input) in items(get(&scenario, "calls")).iter().enumerate() {
        if let Some(Value::Number(now)) = clocks.get(at) {
            clock = *now;
        }
        set_introspection_clock(Some(clock));
        let input = input.as_object().unwrap().clone();
        results.push(settled(tool.execute(input, context.clone()).await));
    }
    set_introspection_clock(None);
    let calls = log.borrow().clone();
    (results, calls)
}

pub fn run_limiter(steps: &Value) -> Value {
    reset_rate_limits();
    let results = items(Some(steps))
        .iter()
        .map(|step| {
            set_introspection_clock(Some(num(step, "now")));
            check_tool_rate_limit(&get_str(step, "name").unwrap())
                .map_or(Value::Null, |r| encode_result(&r))
        })
        .collect::<Vec<_>>();
    set_introspection_clock(None);
    Value::Array(results)
}

pub fn run_section(input: &Value) -> Value {
    let heading = get_str(input, "heading").unwrap();
    text(match get(input, "items") {
        Some(list) => build_section(&heading, &strings(Some(list))),
        None => unavailable_section(&heading, &get_str(input, "reason").unwrap()),
    })
}

pub fn ring() -> Vec<Value> {
    sb_log::logger::get_log_ring_buffer()
        .iter()
        .map(logged)
        .collect()
}
