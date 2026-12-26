//! The matrix itself and the pure reporting: the honesty rules live here.

use sb_js::JsString;
use sb_js::json::{Object, Value};

/// One row of the matrix.
#[derive(Clone, Copy, Debug)]
pub struct Scenario {
    pub id: &'static str,
    pub title: &'static str,
    pub runnable_here: bool,
    /// What a runnable scenario measured.
    pub scope: Option<&'static str>,
    /// Why the others are not run.
    pub why_not: Option<&'static str>,
}

pub const ACCEPTANCE_SCENARIOS: [Scenario; 5] = [
    Scenario {
        id: "clean-install",
        title: "Clean install",
        runnable_here: true,
        scope: Some(
            "the packed published file set (npm pack) extracted into an empty root and booted against a fresh home; dependencies supplied from this checkout's node_modules, so npm registry resolution is NOT exercised",
        ),
        why_not: None,
    },
    Scenario {
        id: "upgrade",
        title: "Upgrade from an older installed version",
        runnable_here: true,
        scope: Some(
            "a REAL previous release (explicit --previous-release, a fixture tarball, or the npm registry/cache) is installed and booted, it writes state, this release's file set is laid over it in place, and the upgraded install boots against the SAME home with its databases intact; when no genuinely older release is reachable the scenario reports NOT RUN rather than stamping this release with an older version number; the auto-updater's own download/restart path is NOT exercised",
        ),
        why_not: None,
    },
    Scenario {
        id: "restore",
        title: "Backup, mutate, restore, verify",
        runnable_here: true,
        scope: Some(
            "real SQLite databases in a temporary installation: scripts/backup.sh produces an archive, rows are deleted and a whole database file removed, scripts/restore.mjs restores from the archive and every row is compared back; remote sync (rclone/S3) is NOT exercised",
        ),
        why_not: None,
    },
    Scenario {
        id: "registry-install",
        title: "Install from the npm registry",
        runnable_here: false,
        scope: None,
        why_not: Some(
            "requires the published strada-brain package and network access to the registry; not attempted here, so `npm i -g strada-brain` remains unproven by this runner",
        ),
    },
    Scenario {
        id: "docker-image",
        title: "Docker image boot",
        runnable_here: false,
        scope: None,
        why_not: Some(
            "Docker is not available on this host, so the Dockerfile/docker-compose deployment is asserted only by the contract tests over those files, never executed",
        ),
    },
];

/// The command line.
#[derive(Clone, Debug, PartialEq)]
pub struct Flags {
    pub only: Option<Vec<String>>,
    pub json: Option<String>,
    pub keep: bool,
    pub boot_timeout_s: f64,
    pub port: f64,
    pub previous_release: Option<String>,
}

/// `parseAcceptanceArgs`; the error is the message the original throws.
pub fn parse_acceptance_args(argv: &[String], cwd: &str) -> Result<Flags, String> {
    let mut flags = Flags {
        only: None,
        json: None,
        keep: false,
        boot_timeout_s: 180.0,
        port: 3940.0,
        previous_release: None,
    };
    let mut args = argv.iter().peekable();
    while let Some(arg) = args.next() {
        if arg == "--keep" {
            flags.keep = true;
            continue;
        }
        let Some(rest) = arg.strip_prefix("--") else {
            return Err(format!("Unexpected argument: {arg}"));
        };
        // `indexOf("=") > 0` counts the dashes, so `--=x` has an empty name.
        let (name, value) = match rest.split_once('=') {
            Some((name, value)) => (name, value.to_owned()),
            None => {
                let value = args.peek().filter(|v| !v.starts_with("--"));
                let Some(value) = value.map(|v| (*v).clone()) else {
                    return Err(format!("Missing value for --{rest}"));
                };
                args.next();
                (rest, value)
            }
        };
        let resolved = || sb_js::path::resolve(&[&value], || cwd.to_owned());
        match name {
            "only" => {
                let ids: Vec<String> = value
                    .split(',')
                    .map(|id| sb_js::trim(id).to_owned())
                    .filter(|id| !id.is_empty())
                    .collect();
                let known: Vec<&str> = ACCEPTANCE_SCENARIOS.iter().map(|s| s.id).collect();
                for id in &ids {
                    if !known.contains(&id.as_str()) {
                        return Err(format!(
                            "Unknown scenario \"{id}\" — known: {}",
                            known.join(", ")
                        ));
                    }
                }
                flags.only = Some(ids);
            }
            "json" => flags.json = Some(resolved()),
            "previous-release" => flags.previous_release = Some(resolved()),
            "boot-timeout-s" => flags.boot_timeout_s = sb_js::number::to_number(&value),
            "port" => flags.port = sb_js::number::to_number(&value),
            _ => return Err(format!("Unknown flag --{name}")),
        }
    }
    Ok(flags)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Proven,
    Failed,
    NotRun,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Proven => "proven",
            State::Failed => "failed",
            State::NotRun => "not-run",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            State::Proven => "PROVEN",
            State::Failed => "FAILED",
            State::NotRun => "NOT RUN",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepState {
    Ok,
    Failed,
    NotMeasured,
}

#[derive(Clone, Debug)]
pub struct Step {
    pub name: String,
    pub state: StepState,
    pub detail: Option<JsString>,
}

#[derive(Clone, Debug)]
pub struct ScenarioResult {
    pub id: String,
    pub title: String,
    pub runnable_here: bool,
    pub state: State,
    pub scope: Option<String>,
    pub why_not: Option<String>,
    pub reason: Option<JsString>,
    pub steps: Vec<Step>,
    pub duration_ms: Option<f64>,
}

impl ScenarioResult {
    /// `{ ...scenario, state, reason, steps: [] }`.
    pub fn of(scenario: &Scenario, state: State, reason: Option<JsString>) -> Self {
        Self {
            id: scenario.id.to_owned(),
            title: scenario.title.to_owned(),
            runnable_here: scenario.runnable_here,
            state,
            scope: scenario.scope.map(str::to_owned),
            why_not: scenario.why_not.map(str::to_owned),
            reason,
            steps: Vec::new(),
            duration_ms: None,
        }
    }

    pub(crate) fn json(&self) -> Value {
        let mut object = Object::default();
        object.insert("id", self.id.as_str());
        object.insert("title", self.title.as_str());
        object.insert("runnableHere", self.runnable_here);
        if let Some(scope) = &self.scope {
            object.insert("scope", scope.as_str());
        }
        if let Some(why) = &self.why_not {
            object.insert("whyNot", why.as_str());
        }
        object.insert("state", self.state.name());
        if let Some(reason) = &self.reason {
            object.insert("reason", reason.clone());
        }
        let steps: Vec<Value> = self
            .steps
            .iter()
            .map(|step| {
                let mut entry = Object::default();
                entry.insert("name", step.name.as_str());
                entry.insert(
                    "state",
                    match step.state {
                        StepState::Ok => "ok",
                        StepState::Failed => "failed",
                        StepState::NotMeasured => "not-measured",
                    },
                );
                if let Some(detail) = &step.detail {
                    entry.insert("detail", detail.clone());
                }
                Value::Object(entry)
            })
            .collect();
        object.insert("steps", Value::Array(steps));
        if let Some(duration) = self.duration_ms {
            object.insert("durationMs", Value::Number(duration));
        }
        Value::Object(object)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub proven: Vec<String>,
    pub failed: Vec<String>,
    pub not_run: Vec<String>,
    pub not_provable_here: Vec<String>,
    pub verdict: String,
}

/// Counts by outcome, split by whether the host can run the scenario at all.
pub fn summarize_acceptance(results: &[ScenarioResult]) -> Summary {
    let ids = |keep: &dyn Fn(&ScenarioResult) -> bool| -> Vec<String> {
        results
            .iter()
            .filter(|r| keep(r))
            .map(|r| r.id.clone())
            .collect()
    };
    let runnable = results.iter().filter(|r| r.runnable_here).count();
    let proven = ids(&|r| r.runnable_here && r.state == State::Proven);
    let failed = ids(&|r| r.state == State::Failed);
    let not_run = ids(&|r| r.runnable_here && r.state == State::NotRun);
    let not_provable_here = ids(&|r| !r.runnable_here);
    let verdict = if !failed.is_empty() {
        format!("FAILED: {}", failed.join(", "))
    } else if !not_run.is_empty() {
        format!("NOT PROVEN: {} did not run", not_run.join(", "))
    } else {
        format!("PROVEN: {}/{runnable} runnable scenarios", proven.len())
    };
    Summary {
        proven,
        failed,
        not_run,
        not_provable_here,
        verdict,
    }
}

/// 1 on a failure, 3 on a runnable scenario that did not run, 0 only when every runnable
/// scenario is proven.
pub fn exit_code_for_acceptance(results: &[ScenarioResult]) -> u8 {
    if results.iter().any(|r| r.state == State::Failed) {
        return 1;
    }
    if results
        .iter()
        .any(|r| r.runnable_here && r.state != State::Proven)
    {
        return 3;
    }
    0
}

/// `s.padEnd(width)`.
fn pad_end(text: &str, width: usize) -> String {
    let pad = width.saturating_sub(sb_js::len16(text));
    format!("{text}{}", " ".repeat(pad))
}

pub fn format_acceptance_report(results: &[ScenarioResult]) -> String {
    let summary = summarize_acceptance(results);
    let mut lines: Vec<String> = [
        "",
        "Release acceptance matrix",
        "=========================",
        "",
    ]
    .map(str::to_owned)
    .into();
    let width = results
        .iter()
        .map(|r| sb_js::len16(&r.id))
        .max()
        .unwrap_or(0);
    let gap = " ".repeat(width);
    for result in results {
        lines.push(format!(
            "{}  {}  {}",
            pad_end(&result.id, width),
            pad_end(result.state.label(), 7),
            result.title
        ));
        let scope = if result.runnable_here {
            &result.scope
        } else {
            &result.why_not
        };
        lines.push(format!(
            "{gap}  scope: {}",
            scope.as_deref().unwrap_or("undefined")
        ));
        if let Some(reason) = result.reason.as_ref().filter(|r| !r.is_empty()) {
            lines.push(format!("{gap}  reason: {reason}"));
        }
        for step in &result.steps {
            let label = match step.state {
                StepState::Ok => "ok",
                StepState::Failed => "FAILED",
                StepState::NotMeasured => "NOT MEASURED",
            };
            let detail = match step.detail.as_ref().filter(|d| !d.is_empty()) {
                Some(detail) => format!(" — {detail}"),
                None => String::new(),
            };
            lines.push(format!("{gap}    [{label}] {}{detail}", step.name));
        }
        lines.push(String::new());
    }
    lines.push(format!("Verdict: {}.", summary.verdict));
    if !summary.not_provable_here.is_empty() {
        lines.push(format!(
            "Not provable on this host (reported NOT RUN, never as a pass): {}.",
            summary.not_provable_here.join(", ")
        ));
    }
    lines.join("\n")
}
