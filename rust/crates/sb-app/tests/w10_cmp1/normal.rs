//! What may differ between two runs of one daemon, each named here and nowhere else, and the
//! comparison of what two runs did. A kill test compares with the same.

use std::collections::HashMap;

use sb_js::Regex;
use sb_js::json::{self, Value};
use sb_replay::shadow::{Effects, Entry};

/// One named difference that is no difference: where `pattern` matches, its first group (or the
/// whole match) is written as `<name>`, numbered by first appearance when `counted`.
pub struct Rule {
    pub name: &'static str,
    pub pattern: &'static str,
    pub counted: bool,
}

const fn rule(name: &'static str, pattern: &'static str, counted: bool) -> Rule {
    Rule {
        name,
        pattern,
        counted,
    }
}

/// Every one, in the order they are applied.
pub const RULES: &[Rule] = &[
    // The clock of neither side is pinned.
    rule(
        "iso-time",
        r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?Z?",
        false,
    ),
    rule("log-time", r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d", false),
    rule(
        "epoch-ms",
        r"(?<![\d.])1[6-9]\d{11}(?:\.\d+)?(?![\d])",
        false,
    ),
    // A duration that was measured.
    rule(
        "measured-ms",
        r#""(?:ms|durationMs|elapsedMs|latencyMs|uptimeMs|lastCheckMs)":(\d+(?:\.\d+)?)"#,
        false,
    ),
    // Random ids, the same one written the same within a run.
    rule(
        "uuid",
        r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}",
        true,
    ),
    rule("task-id", r"task_([0-9a-f]{8})\b", true),
    rule(
        "token",
        r#""(?:profileToken|reconnectToken)":"([^"]+)""#,
        true,
    ),
    // The id of the daemon's process where it names itself.
    rule("pid", r#""pid":(\d+)"#, false),
    // The random part of the id of a seeded instinct.
    rule("seed-id", r"seed_<epoch-ms>_([0-9a-f]{8})", false),
    // The identity's uptime is measured, and so is the retrieval time the metrics keep.
    rule("uptime", r"(?<='cumulative_uptime_ms' \| ')\d+", false),
    rule(
        "retrieval-time",
        r"(?<='retrieval_<uuid \d+>' \| )\d+",
        false,
    ),
    // The duration a task metric keeps, its last column.
    rule(
        "task-duration",
        r"(?<=^'metric_<uuid \d+>' \|.* \| )\d+$",
        false,
    ),
    // The hash of a random profile token.
    rule(
        "token-hash",
        r"^'<uuid \d+>' \| (X'[0-9A-F]{64}') \|",
        false,
    ),
];

pub struct Normalizer {
    rules: Vec<(&'static Rule, Regex)>,
    seen: HashMap<(&'static str, String), usize>,
    /// Text that names the place or the run, and what stands for it.
    places: Vec<(String, &'static str)>,
}

impl Normalizer {
    pub fn new(places: Vec<(String, &'static str)>) -> Normalizer {
        Normalizer {
            rules: RULES
                .iter()
                .map(|r| (r, Regex::new(r.pattern, "g").unwrap()))
                .collect(),
            seen: HashMap::new(),
            places,
        }
    }

    pub fn text(&mut self, text: &str) -> String {
        self.apply(text, true)
    }

    /// As `text`, but a counted value that was not met before gets no number: rows are sorted
    /// by this, so that a random id does not decide which of two is met first.
    fn masked(&mut self, text: &str) -> String {
        self.apply(text, false)
    }

    fn apply(&mut self, text: &str, count: bool) -> String {
        let mut out = text.to_owned();
        for (place, name) in &self.places {
            out = out.replace(place.as_str(), name);
        }
        for (rule, regex) in &mut self.rules {
            let seen = &mut self.seen;
            regex.set_last_index(0);
            out = regex
                .replace_with(&out, |found| {
                    let whole = found.groups.first().cloned().flatten().unwrap_or_default();
                    let part = found.groups.get(1).cloned().flatten();
                    let value = part.clone().unwrap_or_else(|| whole.clone());
                    let key = (rule.name, value);
                    if rule.counted && count {
                        let next = seen.len();
                        seen.entry(key.clone()).or_insert(next);
                    }
                    let stands = match seen.get(&key).filter(|_| rule.counted) {
                        Some(n) => format!("<{} {n}>", rule.name),
                        None => format!("<{}>", rule.name),
                    };
                    match part {
                        Some(part) => whole.replacen(&part, &stands, 1),
                        None => stands,
                    }
                })
                .unwrap();
        }
        out
    }
}

/// The frames without the progress note a slow turn sends: a stream of its own whose update
/// starts with `Stage: `. It is sent by the clock, so the original has it only when loaded.
fn without_progress(frames: &[String]) -> Vec<&String> {
    let stream = |frame: &str| -> Option<String> {
        let value = json::parse(frame).ok()?;
        let id = value.get("streamId")?.as_str()?.to_string_lossy();
        Some(id)
    };
    let slow: Vec<String> = frames
        .iter()
        .filter(|f| f.contains("\"delta\":\"Stage: "))
        .filter_map(|f| stream(f))
        .collect();
    frames
        .iter()
        .filter(|f| stream(f).is_none_or(|id| !slow.contains(&id)))
        .collect()
}

/// What one daemon did, as normalised lines under a name each.
pub fn sections(
    effects: &Effects,
    frames: &[String],
    places: Vec<(String, &'static str)>,
) -> Vec<(String, Vec<String>)> {
    let mut n = Normalizer::new(places);
    let mut out = Vec::new();
    let lines =
        |n: &mut Normalizer, text: &str| text.lines().map(|l| n.text(l)).collect::<Vec<_>>();
    out.push((
        "exit".to_owned(),
        vec![format!(
            "{:?} left running {}",
            effects.exit, effects.left_running
        )],
    ));
    out.push((
        "frames".to_owned(),
        without_progress(frames).iter().map(|f| n.text(f)).collect(),
    ));
    out.push((
        "requests".to_owned(),
        effects
            .requests
            .iter()
            .map(|r| {
                n.text(&format!(
                    "{} {} {}",
                    r.method,
                    r.target,
                    String::from_utf8_lossy(&r.body)
                ))
            })
            .collect(),
    ));
    let stdout = String::from_utf8_lossy(&effects.stdout).into_owned();
    out.push(("log".to_owned(), lines(&mut n, &stdout)));
    let stderr = String::from_utf8_lossy(&effects.stderr).into_owned();
    out.push(("stderr".to_owned(), lines(&mut n, &stderr)));
    for (name, entry) in &effects.tree {
        if name.starts_with("home/fakes") {
            continue;
        }
        let name = n.text(name);
        match entry {
            Entry::Dir { mode } => out.push((name, vec![format!("folder {mode:o}")])),
            Entry::Link { target } => out.push((name, vec![format!("link {}", n.text(target))])),
            Entry::Other => out.push((name, vec!["socket or pipe".to_owned()])),
            Entry::File { mode, bytes, .. } => {
                let mut rows = vec![format!("file {mode:o}")];
                match std::str::from_utf8(bytes) {
                    Ok(text) => rows.extend(lines(&mut n, text)),
                    Err(_) => rows.push(format!("{} bytes {}", bytes.len(), sb_js_hex(bytes))),
                }
                out.push((name, rows));
            }
            Entry::Database { mode, beside, dump } => database(
                &mut n,
                &mut out,
                &name,
                &format!("database {mode:o} {beside:?}"),
                dump,
            ),
        }
    }
    out
}

fn sb_js_hex(bytes: &[u8]) -> String {
    bytes.iter().take(64).map(|b| format!("{b:02x}")).collect()
}

/// The schema as it is, and each table's rows normalised and then in their own order: random
/// ids change the order the dump had them in.
fn database(
    n: &mut Normalizer,
    out: &mut Vec<(String, Vec<String>)>,
    name: &str,
    head: &str,
    dump: &Value,
) {
    let text = |v: Option<&Value>| v.map(|v| json::stringify(v).unwrap()).unwrap_or_default();
    let mut schema = vec![head.to_owned()];
    for part in [
        "journalMode",
        "userVersion",
        "applicationId",
        "pageSize",
        "autoVacuum",
        "encoding",
    ] {
        schema.push(format!("{part} {}", text(dump.get(part))));
    }
    if let Some(master) = dump.get("master").and_then(Value::as_array) {
        schema.extend(master.iter().map(|row| text(Some(row))));
    }
    out.push((format!("{name} schema"), schema));
    if let Some(Value::Object(tables)) = dump.get("tables") {
        for (table, held) in tables.iter() {
            let table = table.to_string_lossy();
            let info = held.get("info").map(|i| text(Some(i))).unwrap_or_default();
            out.push((format!("{name} table_info {table}"), vec![info]));
            let mut rows: Vec<String> = held
                .get("rows")
                .and_then(Value::as_array)
                .map(|rows| {
                    rows.iter()
                        .map(|row| {
                            // The values as SQL writes them; the bytes say the same again.
                            let Value::Object(row) = row else {
                                return text(Some(row));
                            };
                            row.iter()
                                .filter(|(k, _)| k.to_string_lossy().starts_with('q'))
                                .map(|(_, v)| {
                                    v.as_str().map(|s| s.to_string_lossy()).unwrap_or_default()
                                })
                                .collect::<Vec<_>>()
                                .join(" | ")
                        })
                        .collect()
                })
                .unwrap_or_default();
            rows.sort_by_cached_key(|r| (n.masked(r), r.clone()));
            let rows = rows.iter().map(|r| n.text(r)).collect::<Vec<_>>();
            let mut rows = rows;
            rows.sort();
            out.push((format!("{name} rows {table}"), rows));
        }
    }
}

/// The report's lines without the expected ones, and the expected ones that did not occur.
pub fn against(report: Vec<String>, expected: &[super::expected::Expected]) -> Vec<String> {
    let mut used = vec![false; expected.len()];
    let mut out: Vec<String> = report
        .into_iter()
        .filter(|line| {
            let found = expected.iter().position(|(section, part, _)| {
                line.strip_prefix(&format!("[{section}] "))
                    .is_some_and(|rest| rest.contains(part))
            });
            match found {
                Some(i) => {
                    used[i] = true;
                    false
                }
                None => true,
            }
        })
        .collect();
    for ((section, part, why), used) in expected.iter().zip(used) {
        if !used {
            out.push(format!("expected and gone: [{section}] {part} ({why})"));
        }
    }
    out
}

/// The strand of detached work a log line belongs to. No other section has strands.
fn strand(section: &str, line: &str) -> Option<usize> {
    if section != "log" && !section.ends_with("strada-brain.log") {
        return None;
    }
    if super::expected::UNPLACED
        .iter()
        .any(|part| line.contains(part))
    {
        return Some(super::expected::STRANDS.len());
    }
    super::expected::STRANDS
        .iter()
        .position(|parts| parts.iter().any(|part| line.contains(part)))
}

/// Both sides' sections as text, for a reader of a report.
pub fn written(sections: &[(String, Vec<String>)]) -> String {
    sections
        .iter()
        .map(|(name, lines)| format!("== {name}\n{}\n", lines.join("\n")))
        .collect()
}

/// What the two did differently: per section, the lines only one of them has, and a note when
/// the lines are the same in another order.
pub fn report(original: &[(String, Vec<String>)], port: &[(String, Vec<String>)]) -> Vec<String> {
    let mut out = Vec::new();
    let mut names: Vec<&String> = original.iter().chain(port).map(|(n, _)| n).collect();
    names.sort();
    names.dedup();
    for name in names {
        let find = |side: &[(String, Vec<String>)]| {
            side.iter().find(|(n, _)| n == name).map(|(_, l)| l.clone())
        };
        match (find(original), find(port)) {
            (Some(a), Some(b)) if a == b => {}
            (Some(a), Some(b)) => {
                let mut rest = b.clone();
                let (mut only_a, mut common) = (Vec::new(), Vec::new());
                for line in &a {
                    match rest.iter().position(|l| l == line) {
                        Some(at) => {
                            rest.remove(at);
                            if strand(name, line).is_none() {
                                common.push(line);
                            }
                        }
                        None => only_a.push(line),
                    }
                }
                // The order of what both have: a line one side lacks hides no swap.
                let mut gone = rest.clone();
                let ordered: Vec<&String> = b
                    .iter()
                    .filter(|line| strand(name, line).is_none())
                    .filter(|line| match gone.iter().position(|l| l == *line) {
                        Some(at) => {
                            gone.remove(at);
                            false
                        }
                        None => true,
                    })
                    .collect();
                if let Some(at) = common.iter().zip(&ordered).position(|(x, y)| x != y) {
                    out.push(format!(
                        "[{name}] other order from common line {at}: original {:?} port {:?}",
                        common.get(at),
                        ordered.get(at)
                    ));
                }
                for index in 0..super::expected::STRANDS.len() {
                    let of = |lines: &[String]| -> Vec<String> {
                        lines
                            .iter()
                            .filter(|line| strand(name, line) == Some(index))
                            .cloned()
                            .collect()
                    };
                    let (x, y) = (of(&a), of(&b));
                    let mut sorted = (x.clone(), y.clone());
                    sorted.0.sort();
                    sorted.1.sort();
                    // A line only one side has is told below.
                    if x != y && sorted.0 == sorted.1 {
                        out.push(format!(
                            "[{name}] strand {index}: original {x:?} port {y:?}"
                        ));
                    }
                }
                out.extend(
                    only_a
                        .iter()
                        .map(|l| format!("[{name}] only original: {l}")),
                );
                out.extend(rest.iter().map(|l| format!("[{name}] only port: {l}")));
            }
            (a, _) => out.push(format!(
                "[{name}] only {}",
                if a.is_some() { "original" } else { "port" }
            )),
        }
    }
    out
}
