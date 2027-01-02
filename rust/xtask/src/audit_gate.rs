//! `scripts/ci/audit-gate.mjs`: `npm audit` at high, except for advisories a dated exception
//! covers at the exact install paths it names.

use std::process::Stdio;

use sb_js::json::{self, Value};

use crate::support::{
    Ctx, Failure, Result, command_failure, entries, iterate, join, matches, node_shell,
    node_shell_name, npm_tool, present, property, re, read_json, spawn_failure, string_of,
    utc_date,
};

fn rank(severity: &str) -> f64 {
    match severity {
        "info" => 0.0,
        "low" => 1.0,
        "moderate" => 2.0,
        "high" => 3.0,
        "critical" => 4.0,
        // A name every object inherits is a function there: it compares as no number.
        "__proto__"
        | "__defineGetter__"
        | "__defineSetter__"
        | "__lookupGetter__"
        | "__lookupSetter__"
        | "constructor"
        | "hasOwnProperty"
        | "isPrototypeOf"
        | "propertyIsEnumerable"
        | "toLocaleString"
        | "toString"
        | "valueOf" => f64::NAN,
        _ => 0.0,
    }
}

/// The GHSA id at the end of the advisory's URL, otherwise its source number or title.
pub fn advisory_id(via: &Value) -> Result<String> {
    let url = property(via, "url")?;
    let url = present(url).map_or_else(String::new, |u| string_of(Some(u)));
    let mut ghsa = re(r"\/(GHSA-[\w-]+)\s*$", "");
    let units = crate::support::units(&url);
    if let Some(m) = ghsa.exec(&units)
        && let Some(id) = m.group(&units, 1)
    {
        return Ok(crate::support::text(id));
    }
    let fallback = present(via.get("source")).or_else(|| present(via.get("title")));
    Ok(fallback.map_or_else(|| "unknown".to_owned(), |v| string_of(Some(v))))
}

/// What is wrong with the exceptions file, if anything.
#[must_use]
pub fn validate_exceptions(exceptions: &Value) -> Vec<String> {
    let Some(list) = exceptions.as_array() else {
        return vec!["the exceptions file must hold an array".to_owned()];
    };
    let mut problems = Vec::new();
    for (i, e) in list.iter().enumerate() {
        let at = format!("exception #{}", i + 1);
        let string = |key: &str| e.get(key).and_then(Value::as_str);
        if string("project").is_none_or(|s| s.is_empty()) {
            problems.push(format!("{at}: project missing"));
        }
        if string("advisory").is_none_or(|s| !matches(&mut re("^GHSA-", ""), &s.to_string_lossy()))
        {
            problems.push(format!("{at}: advisory must be a GHSA id"));
        }
        if e.get("nodes")
            .and_then(Value::as_array)
            .is_none_or(<[Value]>::is_empty)
        {
            problems.push(format!("{at}: nodes must name the install paths it covers"));
        }
        if string("reason").is_none_or(|s| s.len() < 40) {
            problems.push(format!("{at}: reason must say why, in a sentence or more"));
        }
        if string("expires")
            .is_none_or(|s| !matches(&mut re(r"^\d{4}-\d{2}-\d{2}$", ""), &s.to_string_lossy()))
        {
            problems.push(format!("{at}: expires must be YYYY-MM-DD"));
        }
    }
    problems
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Verdict {
    pub ok: bool,
    pub blocking: Vec<String>,
    pub exempted: Vec<String>,
    pub stale: Vec<String>,
}

/// Judges one project's `npm audit --json` report.
pub fn judge_audit(
    report: &Value,
    exceptions: &[Value],
    project: &str,
    today: &str,
    level: &str,
) -> Result<Verdict> {
    let mut mine = Vec::new();
    for e in exceptions {
        if property(e, "project")?
            .and_then(Value::as_str)
            .map(sb_js::JsString::to_string_lossy)
            == Some(project.to_owned())
        {
            mine.push(e);
        }
    }
    let mut verdict = Verdict::default();
    let mut used = vec![false; mine.len()];
    let vulnerabilities = present(property(report, "vulnerabilities")?);
    for (name, entry) in vulnerabilities.map(entries).unwrap_or_default() {
        let vias = match present(property(&entry, "via")?) {
            Some(via) => iterate(via)?,
            None => Vec::new(),
        };
        for via in &vias {
            // A string `via` is a dependency path to another entry, judged on its own.
            if !matches!(via, Value::Object(_) | Value::Array(_)) {
                continue;
            }
            let severity = string_of(via.get("severity"));
            if rank(&severity) < rank(level) {
                continue;
            }
            let id = advisory_id(via)?;
            let nodes = match present(entry.get("nodes")) {
                Some(nodes) => iterate(nodes)?,
                None => Vec::new(),
            };
            for node in &nodes {
                let shown = string_of(Some(node));
                let cover = mine.iter().position(|e| {
                    e.get("advisory")
                        .and_then(Value::as_str)
                        .map(sb_js::JsString::to_string_lossy)
                        == Some(id.clone())
                        && covers(e, node)
                });
                let Some(at) = cover else {
                    let title =
                        present(via.get("title")).map_or_else(String::new, |t| string_of(Some(t)));
                    let line = format!("{severity} {id} ({name}) at {shown}: {title}");
                    verdict.blocking.push(sb_js::trim(&line).to_owned());
                    continue;
                };
                let expires = string_of(mine.get(at).and_then(|e| e.get("expires")));
                if sb_js::cmp16(&expires, today).is_lt() {
                    verdict.blocking.push(format!(
                        "{severity} {id} ({name}) at {shown}: its exception expired on {expires}"
                    ));
                } else {
                    if let Some(u) = used.get_mut(at) {
                        *u = true;
                    }
                    let line = format!("{id} ({name}) at {shown} — excepted until {expires}");
                    if !verdict.exempted.contains(&line) {
                        verdict.exempted.push(line);
                    }
                }
            }
        }
    }
    for (e, used) in mine.iter().zip(used) {
        if !used {
            let nodes = e.get("nodes").and_then(Value::as_array).unwrap_or_default();
            verdict.stale.push(format!(
                "{} ({})",
                string_of(e.get("advisory")),
                join(nodes, ", ")
            ));
        }
    }
    verdict.ok = verdict.blocking.is_empty();
    Ok(verdict)
}

/// `e.nodes.includes(node)`.
fn covers(e: &Value, node: &Value) -> bool {
    match e.get("nodes") {
        Some(Value::Array(nodes)) => nodes.iter().any(|n| match (n, node) {
            (Value::String(a), Value::String(b)) => a == b,
            (Value::Number(a), Value::Number(b)) => a == b || (a.is_nan() && b.is_nan()),
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Null, Value::Null) => true,
            _ => false,
        }),
        Some(Value::String(nodes)) => {
            let needle = sb_js::JsString::from(string_of(Some(node)).as_str());
            nodes.index_of(&needle, 0).is_some()
        }
        _ => false,
    }
}

/// `npm audit --json` in the current directory: npm exits non-zero whenever it finds anything,
/// and the report is still on stdout.
fn npm_audit(ctx: &Ctx<'_>) -> std::result::Result<String, String> {
    let (npm, args) = (npm_tool("npm"), ["audit", "--json"]);
    let output = node_shell(&npm, &args, &ctx.env, &ctx.cwd)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| spawn_failure(&e, "spawnSync", &node_shell_name(&npm, &ctx.env)))?;
    let raw = String::from_utf8_lossy(&output.stdout).into_owned();
    if output.status.success() || !raw.is_empty() {
        Ok(raw)
    } else {
        Err(command_failure(&npm, &args, &output.stderr))
    }
}

/// The command. The exceptions file is the repository's; the project is the current directory.
pub fn main(ctx: &mut Ctx<'_>) -> Result<i32> {
    let real = |p: &std::path::Path| {
        let given = p.to_string_lossy().into_owned();
        sb_log::node_fs::realpath_js(&given).unwrap_or(given)
    };
    // `process.cwd()` is a real path, except on Windows, where it is the folder as it was named.
    let cwd = if cfg!(windows) {
        ctx.cwd.to_string_lossy().into_owned()
    } else {
        real(&ctx.cwd)
    };
    let mut project = sb_js::path::relative(&real(&ctx.root), &cwd, || "/".to_owned())
        .replace(std::path::MAIN_SEPARATOR, "/");
    if project.is_empty() {
        ".".clone_into(&mut project);
    }
    let file = crate::ratchets::under(&ctx.root, &["scripts/ci/audit-exceptions.json"]);
    let exceptions = read_json(&file)?;
    let problems = validate_exceptions(&exceptions);
    if !problems.is_empty() {
        ctx.error(&format!(
            "audit-gate: scripts/ci/audit-exceptions.json is malformed:\n  - {}",
            problems.join("\n  - ")
        ));
        return Ok(1);
    }
    let raw = match npm_audit(ctx) {
        Ok(raw) => raw,
        Err(message) => {
            ctx.error(&format!(
                "audit-gate: npm audit produced no report: {message}"
            ));
            return Ok(1);
        }
    };
    let report = json::parse(&raw).map_err(|e| Failure(e.message))?;
    let today = utc_date(std::time::SystemTime::now());
    let list = exceptions.as_array().unwrap_or_default();
    let verdict = judge_audit(&report, list, &project, &today, "high")?;
    for line in &verdict.exempted {
        ctx.log(&format!("audit-gate: excepted {line}"));
    }
    for line in &verdict.stale {
        ctx.log(&format!(
            "audit-gate: exception no longer needed, delete it: {line}"
        ));
    }
    if verdict.ok {
        ctx.log(&format!(
            "audit-gate ({project}): no unexcepted advisory at or above high."
        ));
        Ok(0)
    } else {
        ctx.error(&format!(
            "audit-gate ({project}): {} advisory finding(s) at or above high:\n  - {}",
            verdict.blocking.len(),
            verdict.blocking.join("\n  - ")
        ));
        Ok(1)
    }
}
