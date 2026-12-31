//! `skills/bundled/system-info`: uptime, CPU, memory, disk and network interfaces.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, to_fixed};
use sb_js::trim_units;

use super::common::{concat, fail, join_with, ok, tool_declaration};
use super::github_utils::ExecFile;

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod machine;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use machine::SystemMachine;
#[cfg(windows)]
mod machine_windows;
#[cfg(windows)]
pub use machine_windows::SystemMachine;

/// One address of an interface, as `os.networkInterfaces()` gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkAddress {
    /// `IPv4` or `IPv6`.
    pub family: String,
    pub address: String,
    pub internal: bool,
}

/// What the tools ask of `node:os`. A failure is what the call throws.
pub trait Machine {
    fn uptime(&self) -> Result<f64, AppError>;
    fn loadavg(&self) -> Result<[f64; 3], AppError>;
    /// The model of each CPU.
    fn cpus(&self) -> Result<Vec<String>, AppError>;
    fn totalmem(&self) -> Result<f64, AppError>;
    fn freemem(&self) -> Result<f64, AppError>;
    /// The interfaces by name, in the system's order.
    fn network_interfaces(&self) -> Result<Vec<(String, Vec<NetworkAddress>)>, AppError>;
}

fn format_uptime(seconds: f64) -> String {
    let days = (seconds / 86400.0).floor();
    let hours = ((seconds % 86400.0) / 3600.0).floor();
    let minutes = ((seconds % 3600.0) / 60.0).floor();
    let secs = (seconds % 60.0).floor();

    let mut parts = Vec::new();
    for (value, unit) in [(days, "d"), (hours, "h"), (minutes, "m")] {
        if value > 0.0 {
            parts.push(format!("{}{unit}", number_to_string(value)));
        }
    }
    parts.push(format!("{}s", number_to_string(secs)));
    parts.join(" ")
}

fn fixed(value: f64) -> String {
    to_fixed(value, 2).unwrap_or_default()
}

fn to_gb(bytes: f64) -> String {
    fixed(bytes / (1024.0 * 1024.0 * 1024.0))
}

/// The `catch` of each tool.
fn caught(result: Result<ToolExecutionResult, AppError>) -> ToolExecutionResult {
    result.unwrap_or_else(|e| fail(format!("Error: {}", e.message)))
}

struct Uptime(Rc<dyn Machine>);

#[async_trait::async_trait(?Send)]
impl IToolBase for Uptime {
    tool_declaration!(
        "system_uptime",
        "Returns OS uptime and load averages.",
        r#"{"type":"object","properties":{},"required":[]}"#
    );

    async fn execute(
        &self,
        _input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let read = || {
            let uptime = self.0.uptime()?;
            let [one, five, fifteen] = self.0.loadavg()?;
            Ok(ok(format!(
                "Uptime: {}\nLoad Average (1m / 5m / 15m): {} / {} / {}",
                format_uptime(uptime),
                fixed(one),
                fixed(five),
                fixed(fifteen)
            )
            .as_str()))
        };
        Ok(caught(read()))
    }
}

struct Resources {
    machine: Rc<dyn Machine>,
    exec: ExecFile,
}

impl Resources {
    async fn read(&self) -> Result<ToolExecutionResult, AppError> {
        let cpus = self.machine.cpus()?;
        let cpu_model = cpus.first().map_or("Unknown", String::as_str);
        let total = self.machine.totalmem()?;
        let free = self.machine.freemem()?;

        let mut lines: Vec<JsString> = vec![
            format!("CPU: {cpu_model} ({} cores)", cpus.len())
                .as_str()
                .into(),
            format!(
                "Memory: {} GB used / {} GB total ({} GB free)",
                to_gb(total - free),
                to_gb(total),
                to_gb(free)
            )
            .as_str()
            .into(),
        ];

        // Disk usage via df
        let args = ["-h".to_owned(), "/".to_owned()];
        let df = (self.exec)("df", &args, 5000.0, None)
            .await
            .map_err(|e| AppError::new(e.to_string()))?;
        if df.exit_code == 0 && !df.stdout.is_empty() {
            let mut df_lines = trim_units(df.stdout.units()).split(|&u| u == u16::from(b'\n'));
            if let Some(line) = df_lines.nth(1) {
                lines.push(concat(&[
                    &"Disk: ".into(),
                    &JsString::from_units(line.to_vec()),
                ]));
            }
        } else {
            lines.push("Disk: unavailable".into());
        }

        Ok(ok(join_with(&lines, "\n")))
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for Resources {
    tool_declaration!(
        "system_resources",
        "Returns CPU count/model, total/free memory (GB), and disk usage.",
        r#"{"type":"object","properties":{},"required":[]}"#
    );

    async fn execute(
        &self,
        _input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        Ok(caught(self.read().await))
    }
}

struct Network(Rc<dyn Machine>);

#[async_trait::async_trait(?Send)]
impl IToolBase for Network {
    tool_declaration!(
        "system_network",
        "Returns network interfaces with IP addresses (excluding loopback/internal).",
        r#"{"type":"object","properties":{},"required":[]}"#
    );

    async fn execute(
        &self,
        _input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let read = || {
            let interfaces = self.0.network_interfaces()?;
            // The keys of an object: names that are numbers come first.
            let order: Object = interfaces
                .iter()
                .enumerate()
                .map(|(i, (name, _))| (name.as_str(), i as f64))
                .collect();
            let entries: Vec<String> = order
                .iter()
                .filter_map(|(_, i)| match i {
                    Value::Number(i) => interfaces.get(*i as usize),
                    _ => None,
                })
                .flat_map(|(name, addresses)| {
                    addresses
                        .iter()
                        .filter(|a| !a.internal)
                        .map(move |a| format!("{name}: {} {}", a.family, a.address))
                })
                .collect();
            Ok(ok(if entries.is_empty() {
                "No external network interfaces found.".to_owned()
            } else {
                entries.join("\n")
            }
            .as_str()))
        };
        Ok(caught(read()))
    }
}

impl ITool for Uptime {}
impl ITool for Resources {}
impl ITool for Network {}

pub fn tools(machine: &Rc<dyn Machine>, exec: &ExecFile) -> Vec<Rc<dyn ITool>> {
    vec![
        Rc::new(Uptime(machine.clone())),
        Rc::new(Resources {
            machine: machine.clone(),
            exec: exec.clone(),
        }),
        Rc::new(Network(machine.clone())),
    ]
}
