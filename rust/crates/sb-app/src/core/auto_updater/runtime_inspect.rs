//! Which Strada runtimes are running on this machine, and from where.

use sb_contracts::core::auto_updater::{LocalRuntimeInspection, RuntimeProcessInfo};
use sb_js::json::{self, Value};
use sb_js::{JsString, Regex, number, path, trim};
use sb_rt::{Task, start};

use super::AutoUpdater;
use super::js;

/// A command line of a Strada runtime, however the process list was read (W10-34).
const RUNTIME_COMMAND: &str =
    r"(?:src[\\/]+index\.ts|dist[\\/]+index\.js)\s+(?:start|cli|supervise)(?:\s|$)";

/// A runtime of an installed native program of any version (W10-PKG1): an update leaves the
/// running one in its own folder, beside the one that lists it.
const INSTALLED_COMMAND: &str =
    r"[\\/]\.strada-native[\\/][^\\/]+[\\/]strada\s+(?:start|cli|supervise)(?:\s|$)";

/// The arguments of the npm command (`bin/dist/index.js`) and of an installed program.
const COMMAND_ARGUMENTS: &str =
    r"bin[\\/]+dist[\\/]+index\.js\s+((?:start|cli|supervise)(?:\s.*)?)$";
const INSTALLED_ARGUMENTS: &str =
    r"[\\/]\.strada-native[\\/][^\\/]+[\\/]strada\s+((?:start|cli|supervise)(?:\s.*)?)$";

/// A candidate of the process list.
#[derive(Clone, Debug, PartialEq)]
pub struct ProcessLine {
    pub pid: f64,
    pub command: String,
}

/// A runtime of the Rust engine: the program at the start of the line is this one (W10-SWT1).
/// Node's runtimes are named by the pattern above, this engine's have no script to name.
fn is_own_runtime(command: &str, program: &str) -> bool {
    command
        .strip_prefix(program)
        .filter(|rest| !program.is_empty() && rest.starts_with(char::is_whitespace))
        .and_then(|rest| rest.split_whitespace().next())
        .is_some_and(|word| matches!(word, "start" | "cli" | "supervise"))
}

fn runtimes_only(lines: Vec<ProcessLine>) -> Vec<ProcessLine> {
    let Ok(mut runtime) = Regex::new(RUNTIME_COMMAND, "") else {
        return Vec::new();
    };
    let Ok(mut installed) = Regex::new(INSTALLED_COMMAND, "") else {
        return Vec::new();
    };
    let program = std::env::current_exe()
        .map(|exe| exe.to_string_lossy().into_owned())
        .unwrap_or_default();
    lines
        .into_iter()
        .filter(|line| {
            runtime.test(&line.command).unwrap_or(false)
                || is_own_runtime(&line.command, &program)
                || installed.test(&line.command).unwrap_or(false)
        })
        .collect()
}

/// Without the npm command that only waits for the installed program it started, which Node's
/// engine shows as one process: the same arguments, in the same folder.
fn without_waiting_commands(runtimes: Vec<RuntimeProcessInfo>) -> Vec<RuntimeProcessInfo> {
    let (Ok(mut command), Ok(mut installed)) = (
        Regex::new(COMMAND_ARGUMENTS, ""),
        Regex::new(INSTALLED_ARGUMENTS, ""),
    ) else {
        return runtimes;
    };
    let arguments = |pattern: &mut Regex, line: &str| {
        let found = pattern.exec(line).ok()??;
        found.groups.get(1).cloned().flatten()
    };
    let programs: Vec<(Option<String>, String)> = runtimes
        .iter()
        .filter_map(|r| Some((r.cwd.clone(), arguments(&mut installed, &r.command)?)))
        .collect();
    runtimes
        .into_iter()
        .filter(|r| {
            arguments(&mut command, &r.command)
                .is_none_or(|args| !programs.contains(&(r.cwd.clone(), args)))
        })
        .collect()
}

/// `text.split(/\r?\n/)`.
fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l))
}

pub fn parse_ps_runtime_processes(output: &str) -> Vec<ProcessLine> {
    let Ok(mut row) = Regex::new(r"^(\d+)\s+(.*)$", "") else {
        return Vec::new();
    };
    let parsed = lines(output)
        .map(trim)
        .filter(|line| !line.is_empty())
        .filter_map(|line| {
            let found = row.exec(line).ok()??;
            let group = |i: usize| found.groups.get(i).and_then(Option::as_deref);
            let pid = number::parse_int(group(1).unwrap_or(""), 10);
            let command = group(2).map_or("", trim);
            (pid.is_finite() && !command.is_empty()).then(|| ProcessLine {
                pid,
                command: command.to_owned(),
            })
        })
        .collect();
    runtimes_only(parsed)
}

pub fn parse_windows_runtime_processes(output: &str) -> Vec<ProcessLine> {
    windows_lines(output).map_or_else(Vec::new, runtimes_only)
}

/// Nothing where the original's `try` would have caught something.
fn windows_lines(output: &str) -> Option<Vec<ProcessLine>> {
    let data = json::parse(output).ok()?;
    if !js::truthy(Some(&data)) {
        return Some(Vec::new());
    }
    let entries = match data.as_array() {
        Some(entries) => entries.to_vec(),
        None => vec![data.clone()],
    };
    let mut found = Vec::new();
    for entry in entries {
        // `entry.pid` of `null` throws.
        if matches!(entry, Value::Null) {
            return None;
        }
        let pid = match entry.get("pid") {
            Some(Value::String(s)) => number::parse_int(&s.to_string_lossy(), 10),
            Some(Value::Number(n)) => *n,
            _ => f64::NAN,
        };
        let command = match js::present(entry.get("command")) {
            None => String::new(),
            Some(Value::String(s)) => trim(&s.to_string_lossy()).to_owned(),
            // `trim` is not a function.
            Some(_) => return None,
        };
        if pid.is_finite() && !command.is_empty() {
            found.push(ProcessLine { pid, command });
        }
    }
    Some(found)
}

pub fn parse_lsof_cwd(output: &str) -> Option<String> {
    lines(output)
        .filter_map(|line| line.strip_prefix('n'))
        .map(trim)
        .find(|cwd| !cwd.is_empty())
        .map(str::to_owned)
}

fn current_dir() -> String {
    std::env::current_dir()
        .map(|dir| dir.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub(crate) fn resolve(path_text: &str) -> String {
    path::resolve(&[path_text], current_dir)
}

pub(crate) fn is_same_runtime_root(runtime: &RuntimeProcessInfo, install_root: &str) -> bool {
    runtime
        .cwd
        .as_deref()
        .is_some_and(|cwd| resolve(cwd) == install_root)
}

impl AutoUpdater {
    fn resolve_process_cwd(&self, pid: f64) -> Task<Option<String>> {
        let me = self.clone();
        start(async move {
            let platform = me.0.machine.host.platform();
            let pid_text = number::number_to_string(pid);
            if platform == "win32" {
                let script = format!(
                    "try {{ (Get-CimInstance Win32_Process -Filter \"ProcessId = {pid_text}\").WorkingDirectory }} catch {{ '' }}"
                );
                let output = me
                    .run_command("powershell", &["-Command", &script], 5_000.0, None)
                    .await;
                // Best-effort only.
                return output
                    .ok()
                    .map(|o| trim(&o).to_owned())
                    .filter(|cwd| !cwd.is_empty());
            }

            let lsof = me
                .run_command(
                    "lsof",
                    &["-a", "-p", &pid_text, "-d", "cwd", "-Fn"],
                    5_000.0,
                    None,
                )
                .await;
            if let Some(cwd) = lsof.ok().and_then(|o| parse_lsof_cwd(&o)) {
                return Some(cwd);
            }

            if platform == "linux" {
                let output = me
                    .run_command("pwdx", &[&pid_text], 5_000.0, None)
                    .await
                    .ok()?;
                let mut row = Regex::new(r"^\s*\d+:\s+(.*)$", "m").ok()?;
                let found = row.exec(&output).ok()??;
                let cwd = found.groups.get(1).and_then(Option::as_deref).map(trim)?;
                return (!cwd.is_empty()).then(|| cwd.to_owned());
            }
            None
        })
    }

    fn detect_running_local_runtimes(
        &self,
    ) -> Task<Result<Vec<RuntimeProcessInfo>, super::UpdateError>> {
        let me = self.clone();
        start(async move {
            if let Some(inspector) = &me.0.options.runtime_inspector {
                return inspector().await;
            }
            let own_pid = me.0.machine.pid;
            let listed = if me.0.machine.host.platform() == "win32" {
                let script = "Get-CimInstance Win32_Process | Where-Object { $_.Name -eq 'node.exe' -or $_.Name -eq 'node' } | Select-Object @{Name='pid';Expression={$_.ProcessId}},@{Name='command';Expression={$_.CommandLine}} | ConvertTo-Json -Depth 1";
                me.run_command("powershell", &["-Command", script], 10_000.0, None)
                    .await
                    .map(|o| parse_windows_runtime_processes(&o))
            } else {
                me.run_command("ps", &["-Ao", "pid=,command="], 5_000.0, None)
                    .await
                    .map(|o| parse_ps_runtime_processes(&o))
            };
            let Ok(candidates) = listed else {
                return Ok(Vec::new());
            };

            let mut runtimes = Vec::new();
            for candidate in candidates.into_iter().filter(|c| c.pid != own_pid) {
                let Some(cwd) = me.resolve_process_cwd(candidate.pid).await else {
                    continue;
                };
                if !me.is_strada_install_root(&cwd) {
                    continue;
                }
                runtimes.push(RuntimeProcessInfo {
                    pid: candidate.pid,
                    cwd: Some(cwd),
                    command: candidate.command,
                });
            }
            Ok(without_waiting_commands(runtimes))
        })
    }

    pub fn inspect_local_runtimes(
        &self,
    ) -> Task<Result<LocalRuntimeInspection, super::UpdateError>> {
        let me = self.clone();
        start(async move {
            let install_root = resolve(me.get_install_root());
            let runtimes = me.detect_running_local_runtimes().await?;
            let matching_runtime = runtimes
                .iter()
                .find(|r| is_same_runtime_root(r, &install_root))
                .cloned();
            Ok(LocalRuntimeInspection {
                install_root,
                runtimes,
                matching_runtime,
            })
        })
    }

    pub fn get_post_update_notice(&self) -> Task<Result<Option<JsString>, super::UpdateError>> {
        let me = self.clone();
        start(async move {
            let inspection = me.inspect_local_runtimes().await?;
            let Some(first) = inspection.runtimes.first() else {
                return Ok(None);
            };
            let foreign = inspection
                .runtimes
                .iter()
                .find(|r| !is_same_runtime_root(r, &inspection.install_root));
            let root_of = |r: &RuntimeProcessInfo| {
                r.cwd
                    .clone()
                    .unwrap_or_else(|| "an unknown working directory".to_owned())
            };
            let pid_of = |r: &RuntimeProcessInfo| number::number_to_string(r.pid);
            let notice = if let Some(matching) = &inspection.matching_runtime {
                let primary = format!(
                    "A Strada runtime from this checkout is still running (PID {}). Restart it to load the updated code.",
                    pid_of(matching)
                );
                match foreign {
                    None => primary,
                    Some(foreign) => format!(
                        "{primary} Another local runtime is active from {} (PID {}); that checkout was not updated by this command.",
                        root_of(foreign),
                        pid_of(foreign)
                    ),
                }
            } else {
                let active = foreign.unwrap_or(first);
                format!(
                    "Detected a running Strada runtime from {} (PID {}). This command updated {}, not that checkout. Restart or update the active runtime separately.",
                    root_of(active),
                    pid_of(active),
                    inspection.install_root
                )
            };
            Ok(Some(JsString::from(notice.as_str())))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_starting_with_this_program_and_a_runtime_command_is_a_runtime() {
        let program = std::env::current_exe()
            .map(|exe| exe.to_string_lossy().into_owned())
            .unwrap_or_default();
        let listed = parse_ps_runtime_processes(&format!(
            "7 {program} start --channel web\n8 {program} supervise\n9 {program} status\n\
             10 {program}-other start\n11 /usr/bin/env {program} start\n12 {program} cli\n"
        ));
        let pids: Vec<f64> = listed.iter().map(|line| line.pid).collect();
        assert_eq!(pids, [7.0, 8.0, 12.0]);
    }

    #[test]
    fn an_installed_program_of_another_version_is_a_runtime() {
        let listed = parse_ps_runtime_processes(
            "7 /a/node_modules/.strada-native/1.0.0/strada start\n\
             8 /a/node_modules/.strada-native/1.0.0/strada status\n\
             9 node /a/bin/dist/index.js start --channel web\n",
        );
        let pids: Vec<f64> = listed.iter().map(|line| line.pid).collect();
        assert_eq!(pids, [7.0, 9.0]);
    }

    #[test]
    fn the_npm_command_waiting_for_its_program_is_not_a_second_runtime() {
        let runtime = |pid: f64, cwd: &str, command: &str| RuntimeProcessInfo {
            pid,
            cwd: Some(cwd.to_owned()),
            command: command.to_owned(),
        };
        let program = "/a/node_modules/.strada-native/1.0.0/strada start --channel web";
        let listed = without_waiting_commands(vec![
            runtime(1.0, "/a", "node /a/bin/dist/index.js start --channel web"),
            runtime(2.0, "/a", program),
            // Another folder, other arguments, and Node's own engine stay.
            runtime(3.0, "/b", "node bin/dist/index.js start --channel web"),
            runtime(4.0, "/a", "node bin/dist/index.js start --channel cli"),
            runtime(5.0, "/a", "node /a/dist/index.js start --channel web"),
        ]);
        let pids: Vec<f64> = listed.iter().map(|r| r.pid).collect();
        assert_eq!(pids, [2.0, 3.0, 4.0, 5.0]);
    }
}
