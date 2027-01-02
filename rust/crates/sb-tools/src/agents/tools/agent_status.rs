//! `agents/tools/agent-status.ts`: the agent's own operational status, read only.

use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::{ITool, null_input_error};
use sb_contracts::daemon::daemon_types::DaemonStatusSnapshot;
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, to_fixed};
use sb_records::dashboard::metrics::{DashboardSnapshot, MemoryStats, MetricsCollector};
use sb_records::identity::crash_recovery::format_downtime;
use sb_records::identity::identity_state::IdentityState;

use super::introspection_helpers::{build_section, check_tool_rate_limit, unavailable_section};
use super::js::{self, ok, schema};

/// What the tool reads of a `MetricsCollector`.
pub trait SnapshotSource {
    fn get_snapshot(
        &self,
        memory_stats: Option<MemoryStats>,
    ) -> Result<DashboardSnapshot, AppError>;
}

impl SnapshotSource for MetricsCollector {
    fn get_snapshot(
        &self,
        memory_stats: Option<MemoryStats>,
    ) -> Result<DashboardSnapshot, AppError> {
        Ok(MetricsCollector::get_snapshot(self, memory_stats))
    }
}

/// A callback of the tool's owner; an `Err` is what it threw.
pub type Getter<T> = Box<dyn Fn() -> Result<T, AppError>>;

pub struct AgentStatusTool {
    metrics: Rc<dyn SnapshotSource>,
    get_tool_count: Getter<f64>,
    get_tool_names: Getter<Vec<String>>,
    get_memory_stats: Option<Getter<Option<MemoryStats>>>,
    get_identity_state: Option<Getter<Option<IdentityState>>>,
    get_daemon_status: Option<Getter<Option<DaemonStatusSnapshot>>>,
}

impl AgentStatusTool {
    pub fn new(
        metrics: Rc<dyn SnapshotSource>,
        get_tool_count: Getter<f64>,
        get_tool_names: Getter<Vec<String>>,
        get_memory_stats: Option<Getter<Option<MemoryStats>>>,
        get_identity_state: Option<Getter<Option<IdentityState>>>,
        get_daemon_status: Option<Getter<Option<DaemonStatusSnapshot>>>,
    ) -> Self {
        AgentStatusTool {
            metrics,
            get_tool_count,
            get_tool_names,
            get_memory_stats,
            get_identity_state,
            get_daemon_status,
        }
    }
}

fn yes(flag: bool) -> &'static str {
    if flag { "yes" } else { "no" }
}

/// `new Date(ms).toISOString()`.
fn iso(ms: f64) -> Result<String, AppError> {
    sb_js::date::to_iso_string(ms).ok_or_else(|| {
        let mut error = AppError::new("Invalid time value");
        error.name = "RangeError".to_owned();
        error
    })
}

#[async_trait::async_trait(?Send)]
impl IToolBase for AgentStatusTool {
    fn name(&self) -> String {
        "agent_status".to_owned()
    }

    fn description(&self) -> String {
        "Get your current operational status including uptime, active sessions, tool availability, and memory stats. Use this when a user asks 'what can you do?' or 'how are you doing?' or wants to know your state.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"section":{"type":"string","enum":["overview","tools","memory","identity","daemon","all"],"description":"Which section to return. Defaults to overview. Use 'all' for every section."}},"required":[]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        if let Some(limited) = check_tool_rate_limit("agent_status") {
            return Ok(limited);
        }

        let section = match js::member(&input, "section") {
            Some(Value::String(s)) => ["overview", "tools", "memory", "identity", "daemon", "all"]
                .into_iter()
                .find(|valid| *s == *valid)
                .unwrap_or("overview"),
            _ => "overview",
        };
        let wants = |name: &str| section == name || section == "all";
        let memory = match &self.get_memory_stats {
            Some(get) => get()?,
            None => None,
        };
        let snapshot = self.metrics.get_snapshot(memory)?;

        let mut sections: Vec<String> = Vec::new();

        if wants("overview") {
            let uptime_min = (snapshot.uptime / 60000.0).floor();
            sections.push(build_section(
                "Overview",
                &[
                    format!("**Uptime:** {} minutes", number_to_string(uptime_min)),
                    format!(
                        "**Messages processed:** {}",
                        number_to_string(snapshot.total_messages)
                    ),
                    format!(
                        "**Active sessions:** {}",
                        number_to_string(snapshot.active_sessions)
                    ),
                    format!("**Read-only mode:** {}", yes(snapshot.read_only_mode)),
                ],
            ));
        }

        if wants("tools") {
            let count = (self.get_tool_count)()?;
            let names = (self.get_tool_names)()?;
            sections.push(build_section(
                "Tools",
                &[
                    format!("**Registered tools:** {}", number_to_string(count)),
                    format!("**Available:** {}", names.join(", ")),
                ],
            ));
        }

        if wants("memory") {
            sections.push(match memory {
                Some(memory) => build_section(
                    "Memory",
                    &[
                        format!(
                            "**Total entries:** {}",
                            number_to_string(memory.total_entries)
                        ),
                        format!("**Analysis cache:** {}", yes(memory.has_analysis_cache)),
                    ],
                ),
                None => unavailable_section("Memory", "memory stats not available"),
            });
        }

        if wants("identity") {
            let identity = match &self.get_identity_state {
                Some(get) => get()?,
                None => None,
            };
            sections.push(match identity {
                Some(identity) => {
                    let uptime = format_downtime(identity.cumulative_uptime_ms);
                    let created = iso(identity.first_boot_ts)?;
                    let created = created.split('T').next().unwrap_or_default();
                    build_section(
                        "Identity",
                        &[
                            format!("**Name:** {}", identity.agent_name),
                            format!("**Boot #:** {}", number_to_string(identity.boot_count)),
                            format!("**Total uptime:** {uptime}"),
                            format!("**Created:** {created}"),
                            format!(
                                "**Messages (lifetime):** {}",
                                number_to_string(identity.total_messages)
                            ),
                            format!(
                                "**Tasks (lifetime):** {}",
                                number_to_string(identity.total_tasks)
                            ),
                        ],
                    )
                }
                None => unavailable_section("Identity", "identity state not available"),
            });
        }

        if wants("daemon") {
            let daemon = match &self.get_daemon_status {
                Some(get) => get()?,
                None => None,
            };
            sections.push(match daemon {
                Some(daemon) => {
                    let budget = &daemon.budget_usage;
                    let limit = budget.limit_usd.map_or_else(
                        || "unlimited".to_owned(),
                        |limit| format!("${}", number_to_string(limit)),
                    );
                    let pct = match budget.limit_usd {
                        Some(_) => format!(
                            " ({}%)",
                            to_fixed(budget.pct * 100.0, 1).map_err(js::js_error)?
                        ),
                        None => String::new(),
                    };
                    let running = format!("**Running:** {}", yes(daemon.running));
                    let heartbeat = format!(
                        "**Heartbeat:** every {}s",
                        number_to_string(daemon.interval_ms / 1000.0)
                    );
                    let triggers = format!(
                        "**Triggers:** {} registered",
                        number_to_string(daemon.trigger_count)
                    );
                    let last_tick = match daemon.last_tick {
                        Some(tick) => iso(tick)?,
                        None => "never".to_owned(),
                    };
                    let spent = to_fixed(budget.used_usd, 2).map_err(js::js_error)?;
                    build_section(
                        "Daemon",
                        &[
                            running,
                            heartbeat,
                            triggers,
                            format!("**Last tick:** {last_tick}"),
                            format!("**Budget:** ${spent} / {limit}{pct}"),
                        ],
                    )
                }
                None => unavailable_section("Daemon", "daemon not active"),
            });
        }

        Ok(ok(sections.join("\n\n").as_str()))
    }
}

impl ITool for AgentStatusTool {
    /// The call is counted before the input is read.
    fn execute_raw(
        &self,
        input: &Value,
        _context: &ToolContext,
    ) -> Option<LocalFuture<'_, Result<ToolExecutionResult, AppError>>> {
        matches!(input, Value::Null).then(|| {
            Box::pin(async {
                check_tool_rate_limit("agent_status").ok_or_else(|| null_input_error("section"))
            }) as LocalFuture<'_, _>
        })
    }
}
