//! `tasks/test-verdict.ts`: a test verdict derived from a run's tool evidence, and the run's
//! integrity. `TaskTestVerdict` and `TaskRunIntegrity` themselves are in `sb-contracts`.

use std::collections::HashSet;

use sb_contracts::tasks::test_verdict::{TaskRunIntegrity, TaskTestVerdict};
use sb_js::json::{Object, Value};
use sb_js::{JsError, JsString};
use sb_values::agents::autonomy::constants::OTHER_TREE_NOTE_PREFIX;
use sb_values::agents::autonomy::terminal_key::{
    RunIntegrity, RunIntegritySource, TerminalKey, worst_terminal,
};
use sb_values::agents::autonomy::terminal_outcome::{RunStatus, terminal_key_of};

/// The most failing test names a verdict carries; the rest are counted.
pub const MAX_NAMED_FAILURES: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettledNodeStatus {
    Ok,
    Failed,
    Skipped,
    Cancelled,
}

/// The shape a supervisor node settles in, as far as the run's integrity reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct SettledNode {
    pub status: SettledNodeStatus,
    pub model: String,
    pub terminal_key: Option<TerminalKey>,
    pub infrastructure_fault: bool,
}

/// A model name that identifies a worker; "unknown" names nobody.
fn names_a_model(model: &str) -> bool {
    !sb_js::trim(model).is_empty() && model != "unknown"
}

fn is_count(value: f64) -> bool {
    value.is_finite() && value.fract() == 0.0 && value >= 0.0
}

/// A supervisor run's integrity: one key per node that ran, folded to the worst. `None` when no
/// node left a key.
pub fn run_integrity_of_nodes(
    nodes: &[SettledNode],
    unverified_nodes: Option<f64>,
) -> Option<TaskRunIntegrity> {
    let mut terminal_keys = Vec::new();
    let mut worker_models: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    let mut infrastructure_errors = 0.0;
    for node in nodes {
        if node.status == SettledNodeStatus::Skipped {
            continue;
        }
        if names_a_model(&node.model) && seen.insert(node.model.as_str()) {
            worker_models.push(node.model.clone());
        }
        let key = node.terminal_key.or(match node.status {
            SettledNodeStatus::Cancelled => Some(TerminalKey::Interrupted),
            SettledNodeStatus::Failed => Some(TerminalKey::Error),
            _ => None,
        });
        let Some(key) = key else { continue };
        terminal_keys.push(key);
        if key == TerminalKey::Error && node.infrastructure_fault {
            infrastructure_errors += 1.0;
        }
    }
    let worst = worst_terminal(terminal_keys.iter().copied())?;
    Some(TaskRunIntegrity {
        run: RunIntegrity {
            terminal_keys,
            worst,
            source: RunIntegritySource::Spine,
            worker_models,
            nodes: Some(nodes.len() as f64),
            unverified_nodes: unverified_nodes.filter(|n| is_count(*n)),
        },
        infrastructure_errors: Some(infrastructure_errors).filter(|n| *n > 0.0),
    })
}

/// A direct worker run's integrity: the one key its terminal reads as.
pub fn run_integrity_of_run(
    status: RunStatus,
    reason: Option<&str>,
    model: Option<&str>,
) -> TaskRunIntegrity {
    let key = terminal_key_of(reason, Some(status), None);
    TaskRunIntegrity {
        run: RunIntegrity {
            terminal_keys: vec![key],
            worst: key,
            source: RunIntegritySource::Spine,
            worker_models: model
                .filter(|m| names_a_model(m))
                .map(|m| vec![m.to_owned()])
                .unwrap_or_default(),
            nodes: None,
            unverified_nodes: None,
        },
        infrastructure_errors: None,
    }
}

fn terminal_key(value: &Value) -> Option<TerminalKey> {
    TerminalKey::parse(&value.as_str()?.to_utf8()?)
}

/// A stored integrity read back, or `None` when it does not read as one.
pub fn parse_run_integrity(raw: &Value) -> Option<TaskRunIntegrity> {
    let value = raw.as_object()?;
    let keys: Vec<TerminalKey> = value
        .get("terminalKeys")?
        .as_array()?
        .iter()
        .map(terminal_key)
        .collect::<Option<_>>()?;
    let stored_worst = terminal_key(value.get("worst")?)?;
    let source = match value.get("source")?.as_str()?.to_utf8()?.as_str() {
        "spine" => RunIntegritySource::Spine,
        "legacy-stamp" => RunIntegritySource::LegacyStamp,
        _ => return None,
    };
    let worker_models: Vec<String> = value
        .get("workerModels")?
        .as_array()?
        .iter()
        .map(|m| m.as_str().map(JsString::to_string_lossy))
        .collect::<Option<_>>()?;
    let count = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_number)
            .filter(|n| is_count(*n))
    };
    Some(TaskRunIntegrity {
        run: RunIntegrity {
            // Recomputed, not trusted: a stored "done" beside a stuck key reads stuck.
            worst: worst_terminal(keys.iter().copied()).unwrap_or(stored_worst),
            terminal_keys: keys,
            source,
            worker_models,
            nodes: count("nodes"),
            unverified_nodes: count("unverifiedNodes"),
        },
        infrastructure_errors: count("infrastructureErrors").filter(|n| *n > 0.0),
    })
}

/// The object `JSON.stringify` sees of an integrity.
pub fn run_integrity_value(integrity: &TaskRunIntegrity) -> Value {
    let run = &integrity.run;
    let mut out = Object::new();
    let keys: Vec<Value> = run
        .terminal_keys
        .iter()
        .map(|k| Value::from(k.as_str()))
        .collect();
    out.insert("terminalKeys", keys);
    out.insert("worst", run.worst.as_str());
    out.insert("source", run.source.as_str());
    let models: Vec<Value> = run
        .worker_models
        .iter()
        .map(|m| Value::from(m.as_str()))
        .collect();
    out.insert("workerModels", models);
    for (key, count) in [
        ("nodes", run.nodes),
        ("unverifiedNodes", run.unverified_nodes),
        ("infrastructureErrors", integrity.infrastructure_errors),
    ] {
        if let Some(count) = count {
            out.insert(key, count);
        }
    }
    Value::Object(out)
}

/// The object `JSON.stringify` sees of a verdict, its properties in the order this module
/// sets them.
pub fn test_verdict_value(verdict: &TaskTestVerdict) -> Value {
    let mut out = Object::new();
    if let Some(green) = verdict.tests_green {
        out.insert("testsGreen", green);
    }
    out.insert("detail", verdict.detail.clone());
    if let Some(unfiltered) = verdict.unfiltered {
        out.insert("unfiltered", unfiltered);
    }
    if let Some(names) = &verdict.failed_tests {
        let names: Vec<Value> = names.iter().map(|n| Value::from(n.as_str())).collect();
        out.insert("failedTests", names);
    }
    if let Some(omitted) = verdict.failed_tests_omitted {
        out.insert("failedTestsOmitted", omitted);
    }
    if let Some(blind) = &verdict.asset_sourcing_blind {
        out.insert("assetSourcingBlind", blind.clone());
    }
    if let Some(integrity) = &verdict.run_integrity {
        out.insert("runIntegrity", run_integrity_value(integrity));
    }
    Value::Object(out)
}

/// A tool observation: result text plus the tool-level error flag if known.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TestEvidence {
    pub content: JsString,
    pub is_error: Option<bool>,
    /// The tool that printed it.
    pub tool_name: Option<String>,
}

/// The first dead-link sentence in the evidence.
pub fn detect_asset_sourcing_blind(evidence: &[TestEvidence]) -> Result<Option<JsString>, JsError> {
    let dead = re!(
        r#"Unity account (?:is not linked|link expired or was revoked)[^\n"]{0,160}"#,
        ""
    );
    for item in evidence {
        let units = item.content.units();
        if let Some(found) = dead.exec(units)? {
            let text = sb_js::trim_units(found.as_slice(units));
            return Ok(Some(JsString::from_units(text.to_vec())));
        }
    }
    Ok(None)
}

/// The name of a tool without the `mcp__server__` in front of it.
fn bare_name(name: &str) -> &str {
    name.rfind("__")
        .and_then(|at| name.get(at + 2..))
        .unwrap_or(name)
}

fn matches(pattern: crate::re::Pattern, text: &str) -> bool {
    let units: Vec<u16> = text.encode_utf16().collect();
    // An anchored alternation of fixed words cannot run out of backtracking stack.
    pattern.test(&units).unwrap_or(false)
}

fn is_generic_name(bare: &str) -> bool {
    matches(
        re!(
            r"^(?:shell_exec|bash|batch_execute|run_command|execute_command)$",
            "i"
        ),
        bare,
    )
}

/// A tool that runs whatever it is given, and echoes the request back.
pub fn is_generic_runner(tool_name: Option<&str>) -> bool {
    tool_name.is_some_and(|name| is_generic_name(bare_name(sb_js::trim(name))))
}

/// `TEST_CAPABLE_TOOL_RE.test(name)`.
pub fn is_test_tool_name(name: &str) -> bool {
    matches(
        re!(
            r"(?:^|_|\b)(?:unity_(?:test_run|test_rerun_failed|test_results|playmode_test|editmode_test|verify_change|playmode_verify|playthrough)|dotnet_test|run_tests?)$",
            "i"
        ),
        name,
    )
}

/// Can this tool's output be a test run?
pub fn is_test_capable_tool(tool_name: Option<&str>) -> bool {
    let Some(name) = tool_name.map(sb_js::trim).filter(|n| !n.is_empty()) else {
        return false;
    };
    let bare = bare_name(name);
    is_test_tool_name(bare) || is_generic_name(bare)
}

fn test_run_re() -> crate::re::Pattern {
    re!(
        r"(PlayMode|EditMode) verification (FAILED|passed)|(\d+) of (\d+) tests? failed|All (\d+) tests? passed|(PlayMode|EditMode) tests all passed, but the game threw",
        "i"
    )
}

fn red_re() -> crate::re::Pattern {
    re!(
        r"verification FAILED|\d+ of \d+ tests? failed|tests all passed, but the game threw",
        "i"
    )
}

fn lines(text: &[u16]) -> impl Iterator<Item = &[u16]> {
    text.split(|u| *u == u16::from(b'\n'))
}

/// The text without the lines a shell echoes of the command it was given.
pub fn without_echoed_command(text: &JsString) -> Result<JsString, JsError> {
    let prompt = re!(r"^\s*\$ ", "");
    let end_of_echo = re!(r"^\s*(?:Exit code|Duration|⚠|---)", "i");
    let echoed = re!(r"^\s*(?:>|\$>|command:)\s", "i");
    let mut out: Vec<&[u16]> = Vec::new();
    let mut in_echo = false;
    for line in lines(text.units()) {
        if prompt.test(line)? {
            in_echo = true;
            continue;
        }
        if in_echo {
            if end_of_echo.test(line)? {
                in_echo = false;
            } else {
                continue;
            }
        }
        if echoed.test(line)? {
            continue;
        }
        out.push(line);
    }
    Ok(JsString::from_units(out.join(&u16::from(b'\n'))))
}

fn first_units(units: &[u16], count: usize) -> JsString {
    JsString::from_units(units.iter().take(count).copied().collect())
}

/// Every test-run line in `text`, in the order printed, each trimmed and capped at 200 units.
pub fn find_test_run_lines(text: &JsString) -> Result<Vec<JsString>, JsError> {
    let run = test_run_re();
    let mut found = Vec::new();
    if text.is_empty() {
        return Ok(found);
    }
    for line in lines(text.units()) {
        if run.test(line)? {
            found.push(first_units(sb_js::trim_units(line), 200));
        }
    }
    if !found.is_empty() {
        return Ok(found);
    }
    let whole = run.exec(text.units())?;
    Ok(whole
        .map(|m| vec![first_units(m.as_slice(text.units()), 200)])
        .unwrap_or_default())
}

/// The verdict of the last test-run observation in the evidence.
pub fn derive_test_verdict(evidence: &[TestEvidence]) -> Result<TaskTestVerdict, JsError> {
    let mut verdict = TaskTestVerdict::default();
    let blind = detect_asset_sourcing_blind(evidence)?;
    let note: Vec<u16> = OTHER_TREE_NOTE_PREFIX.encode_utf16().collect();
    for item in evidence {
        let tool = item.tool_name.as_deref();
        if !is_test_capable_tool(tool) {
            continue;
        }
        // A record read from an Editor on another copy of the project is not this run's.
        if item.content.units().starts_with(&note) {
            continue;
        }
        let text = if is_generic_runner(tool) {
            without_echoed_command(&item.content)?
        } else {
            item.content.clone()
        };
        let found = find_test_run_lines(&text)?;
        let Some(last_line) = found.last() else {
            continue;
        };
        let mut last_red = None;
        for line in &found {
            if red_re().test(line.units())? {
                last_red = Some(line);
            }
        }
        let red = item.is_error == Some(true) || last_red.is_some();
        let detail = match last_red {
            Some(line) => line.clone(),
            None if red => {
                let mut detail = last_line.clone();
                detail.push_str(" (tool reported an error)");
                detail
            }
            None => last_line.clone(),
        };
        let unfiltered = if re!(r"\bunfiltered\b", "i").test(detail.units())? {
            Some(true)
        } else if re!(r"\bfilter\s*:", "i").test(detail.units())? {
            Some(false)
        } else {
            None
        };
        // Names come from the untrimmed red lines: `detail` is capped for display.
        let mut named: Vec<String> = Vec::new();
        if red {
            let names = re!(
                r"\b[A-Z][A-Za-z0-9]*(?:\.[A-Za-z_][A-Za-z0-9_]*){2,}\b",
                "g"
            );
            let mut seen = HashSet::new();
            for line in lines(text.units()) {
                if !red_re().test(line)? {
                    continue;
                }
                for name in names.all(line)? {
                    let name = String::from_utf16_lossy(&name);
                    if seen.insert(name.clone()) {
                        named.push(name);
                    }
                }
            }
        }
        let omitted = named.len().saturating_sub(MAX_NAMED_FAILURES);
        named.truncate(MAX_NAMED_FAILURES);
        verdict = TaskTestVerdict {
            tests_green: Some(!red),
            detail,
            unfiltered,
            failed_tests: Some(named).filter(|n| !n.is_empty()),
            failed_tests_omitted: Some(omitted as f64).filter(|n| *n > 0.0),
            asset_sourcing_blind: None,
            run_integrity: None,
        };
    }
    verdict.asset_sourcing_blind = blind;
    Ok(verdict)
}
