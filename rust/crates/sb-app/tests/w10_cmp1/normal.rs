//! What may differ between two runs of one daemon, each named here and nowhere else, and the
//! comparison of what two runs did. A kill test compares with the same.

use std::collections::HashMap;

use sb_js::Regex;
use sb_js::json::{self, Object, Value};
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
    // Node's own warnings name the process.
    rule("warning-pid", r"(?<=^\(node:)\d+(?=\) )", false),
    // The clock of neither side is pinned.
    // As `toISOString` writes it. Of any other spelling the seconds are replaced and the rest
    // stays, so that a side that writes a time in another way is seen.
    rule("iso-time", r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z", false),
    rule("iso-second", r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d", false),
    rule("log-time", r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d", false),
    // The time of a file has a fraction, which is zero now and then.
    rule(
        "epoch-ms",
        // Not within a blob's hexadecimal digits.
        r"(?<![\d.A-F])1[6-9]\d{11}(?:\.\d+)?(?![\dA-F])",
        false,
    ),
    // A duration that was measured.
    rule(
        "measured-ms",
        r#""(?:ms|durationMs|elapsedMs|latencyMs|uptimeMs|lastCheckMs)":(\d+(?:\.\d+)?)"#,
        false,
    ),
    // A time a prompt states it measured.
    rule(
        "since-mutation",
        r"(?<=Time since last mutation: )\d+(?=ms)",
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
        r"(?<=^'metric_<uuid \d+>' \|[\s\S]* \| )\d+$",
        false,
    ),
    // The duration of a delegation, measured.
    rule(
        "delegation-duration",
        r"(?<=^\d+ \| '<uuid \d+>' \| '<uuid \d+>' \| '\w+' \| '[^']*' \| '\w+' \| \d+ \| )\d+",
        false,
    ),
    // The random part of a goal's id, and the time in the name of an archived answer.
    rule("goal-id", r"goal_<epoch-ms>_([0-9a-f]{8})", true),
    rule("file-time", r"\d{4}-\d\d-\d\dT\d\d-\d\d-\d\d-\d{3}Z", false),
    // The random parts of a campaign's id and of its milestones' history.
    rule("campaign-id", r"campaign_<epoch-ms>_([0-9a-z]{5})\b", true),
    rule(
        "history-id",
        r"hist_[a-z]+_([0-9a-f]{10}_[0-9a-f]{8})",
        true,
    ),
    // Who holds the budget's lock: the host's name and the process, of this run or of the one
    // that wrote the home.
    rule(
        "owner-pid",
        r"(?<=^'[^']*' \| )\d+(?= \| '<uuid \d+>' \| <epoch-ms> \| \d+ \| <epoch-ms>$)",
        false,
    ),
    rule("owner-host", r"^'[^']*'(?= \| <(?:owner-)?pid> \| )", false),
    // The run that was killed, named by the one that takes over what it left.
    rule("stale-pid", r#"(?<="?stalePid"?:)\d+"#, false),
    rule("stale-host", r#"(?<="?staleHost"?:)"[^"]*""#, false),
    rule("clone-pid", r"(?<=\.clone-)\d+(?=-)", false),
    // A reservation's owner, in `budget_reservations`.
    rule(
        "reservation-pid",
        r"(?<=\| )\d+(?= \| '[^']*' \| <epoch-ms> \| \d+ \| )",
        false,
    ),
    rule(
        "reservation-host",
        r"(?<=\| <reservation-pid> \| )'[^']*'(?= \| <epoch-ms> )",
        false,
    ),
    // What is measured from the clock of the run that made the home.
    rule("elapsed", r#"(?<="(?:elapsed|duration)":)\d+"#, false),
    rule("downtime", r#"(?<="downtimeMs":)\d+"#, false),
    rule("ago", r"\d+(?=m (?:ago|elapsed))", false),
    rule(
        "task-age",
        r"(?<=\b(?:paused|executing|pending|blocked), )\d+(?=m )",
        false,
    ),
    rule("time-left", r"(?<=\dh )\d+(?=m left)", false),
    // Eight digits of a random id.
    rule("task-prefix", r"(?<=\btask-)[0-9a-f]{8}(?=-<uuid )", false),
    // A day's note is named with a hash of the random run it tells of, and its chunks with a
    // hash of that name.
    rule(
        "note-hash",
        r"knowledge/\d{4}-\d\d-\d\d/[a-z0-9-]+-([0-9a-f]{8})\.md",
        true,
    ),
    rule("title-hash", r"(?<=-)[0-9a-f]{8}(?=\.md)", false),
    rule("chunk-id", r"(?<=')[0-9a-f]{32}(?=' \| 'knowledge/)", false),
    // The note's name as its one symbol gives it, without the folder.
    rule(
        "note-name",
        r"(?<='note' \| ')[a-z0-9-]+-[0-9a-f]{8}(?=\.md')",
        false,
    ),
    // A time as the note's search text splits it.
    rule(
        "split-time",
        r"\d{4}-\d\d-\d\d T\d\d:\d\d:\d\d\.\d{3} Z",
        false,
    ),
    // The hash of a note's text, which names its random run.
    rule(
        "note-content",
        r"(?<=<(?:(?:note-hash|uuid)(?: \d+)?|title-hash)>\.md' \| ')[0-9a-f]{16}(?=' \|)",
        false,
    ),
    // The hash of a random profile token.
    rule(
        "token-hash",
        r"^'<uuid \d+>' \| (X'[0-9A-F]{64}') \|",
        false,
    ),
    // The day of the run, where the identity says it was made and in the folder of a day's note.
    // After the rules that find a note by that folder.
    rule("run-day", r"(?<=\*\*Created:\*\* )\d{4}-\d\d-\d\d", false),
    rule("note-day", r"(?<=knowledge/)\d{4}-\d\d-\d\d", false),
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

    fn placed(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for (place, name) in &self.places {
            out = if place.bytes().all(|b| b.is_ascii_digit()) {
                alone(&out, place, name)
            } else {
                out.replace(place.as_str(), name)
            };
        }
        out
    }

    fn apply(&mut self, text: &str, count: bool) -> String {
        let mut out = self.placed(text);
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

/// `number` replaced where no hexadecimal digit stands beside it: a random hash may hold the
/// digits of a port.
fn alone(text: &str, number: &str, name: &str) -> String {
    let (mut out, mut from) = (String::new(), 0);
    let bytes = text.as_bytes();
    for (at, _) in text.match_indices(number) {
        let end = at + number.len();
        let digit = |i: usize| bytes.get(i).is_some_and(u8::is_ascii_hexdigit);
        if (at == 0 || !digit(at - 1)) && !digit(end) {
            out.push_str(text.get(from..at).unwrap_or_default());
            out.push_str(name);
            from = end;
        }
    }
    out.push_str(text.get(from..).unwrap_or_default());
    out
}

/// What one daemon did, as normalised lines under a name each.
pub fn sections(
    effects: &Effects,
    frames: &[String],
    places: Vec<(String, &'static str)>,
) -> Vec<(String, Vec<String>)> {
    let mut n = Normalizer::new(places);
    let mut out = Vec::new();
    // Not `lines()`, which hides a carriage return and whether the last line ends.
    let lines = |n: &mut Normalizer, text: &str| {
        text.split_inclusive('\n')
            .map(|line| match line.strip_suffix('\n') {
                Some(line) => n.text(line),
                None => format!("{} (no newline at the end)", n.text(line)),
            })
            .collect::<Vec<_>>()
    };
    out.push((
        "exit".to_owned(),
        vec![format!(
            "{:?} left running {}",
            effects.exit, effects.left_running
        )],
    ));
    out.push((
        "frames".to_owned(),
        frames.iter().map(|f| n.text(f)).collect(),
    ));
    out.push((
        "requests".to_owned(),
        effects
            .requests
            .iter()
            .map(|r| {
                let rejected = match &r.rejected {
                    Some(why) => format!(" rejected: {why}"),
                    None => String::new(),
                };
                n.text(&format!(
                    "{} {} {}{rejected}",
                    r.method,
                    r.target,
                    String::from_utf8_lossy(&r.body)
                ))
            })
            .collect(),
    ));
    // The order of different headers means nothing.
    out.push((
        "request headers".to_owned(),
        effects
            .requests
            .iter()
            .map(|r| {
                let mut headers = r.headers.clone();
                // The body is compared itself; a length that states it says no more, and one
                // that does not state it stays.
                let length = r.body.len().to_string();
                for (name, value) in &mut headers {
                    if name == "content-length" && *value == length {
                        "<the body's>".clone_into(value);
                    }
                }
                headers.sort_by(|a, b| a.0.cmp(&b.0));
                n.text(&format!("{} {} {headers:?}", r.method, r.target))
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
                    Ok(text) => match name.ends_with(".json").then(|| members(text)).flatten() {
                        Some(members) => rows.extend(members.iter().map(|m| n.text(m))),
                        None => rows.extend(lines(&mut n, text)),
                    },
                    Err(_) => rows.push(format!("{} bytes {}", bytes.len(), hex(bytes))),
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
    // Two files whose names differ by what is normalised are two sections.
    let mut met: HashMap<String, usize> = HashMap::new();
    for (name, _) in &mut out {
        let times = met.entry(name.clone()).or_insert(0);
        *times += 1;
        if *times > 1 {
            *name = format!("{name} ({times})");
        }
    }
    out
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The members of a file that is one object on one line, a line each, so that an expected
/// difference of one member hides none of another. `None` for any other file.
fn members(text: &str) -> Option<Vec<String>> {
    let value = json::parse(text).ok()?;
    if json::stringify(&value).ok()? != text {
        return None;
    }
    let Value::Object(object) = &value else {
        return None;
    };
    Some(
        object
            .iter()
            .map(|(name, held)| {
                let name = json::stringify(&Value::String(name.clone())).unwrap();
                format!("{name}:{}", json::stringify(held).unwrap())
            })
            .collect(),
    )
}

/// A row's values as SQL writes them; the bytes say the same again, but for a NUL.
fn shown(row: &Value) -> String {
    let Value::Object(row) = row else {
        return json::stringify(row).unwrap();
    };
    let of = |key: String| {
        row.get(key.as_str())
            .and_then(Value::as_str)
            .map(|s| s.to_string_lossy())
    };
    (0usize..)
        .map_while(|i| {
            let shown = of(format!("q{i}"))?;
            let bytes = of(format!("h{i}")).unwrap_or_default();
            // `quote` stops at a NUL.
            let cut = of(format!("t{i}")).as_deref() == Some("text")
                && bytes.as_bytes().as_chunks::<2>().0.contains(b"00");
            Some(if cut {
                format!("{shown} bytes {bytes}")
            } else {
                shown
            })
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

/// Whether `table` holds the segments of a text index (`.._fts_data`) over a text that differs
/// from run to run: a random id or a time in it is in the bytes of the segments too. Over any
/// other text they are compared byte for byte.
fn is_random_index(n: &mut Normalizer, tables: &Object, table: &str) -> bool {
    let indexed = table
        .strip_suffix("_data")
        .filter(|indexed| indexed.ends_with("_fts"));
    let rows = indexed
        .and_then(|indexed| tables.get(indexed)?.get("rows"))
        .and_then(Value::as_array);
    rows.unwrap_or_default().iter().any(|row| {
        let row = shown(row);
        n.masked(&row) != n.placed(&row)
    })
}

/// A segment of such an index without its bytes. Its first two rows, the averages and the
/// structure, hold no text.
fn segment(row: &Value) -> String {
    let row = shown(row);
    match row.split_once(" | ") {
        Some((id, _)) if !matches!(id, "1" | "10") => format!("{id} | <fts-segment>"),
        _ => row,
    }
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
            let random = is_random_index(n, tables, &table);
            let info = held.get("info").map(|i| text(Some(i))).unwrap_or_default();
            out.push((format!("{name} table_info {table}"), vec![info]));
            let mut rows: Vec<String> = held
                .get("rows")
                .and_then(Value::as_array)
                .map(|rows| {
                    rows.iter()
                        .map(|row| match random {
                            true => segment(row),
                            false => shown(row),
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

/// An agent's folder is named by a random id, whose number hangs on what was met before it.
fn any_agent(line: &str) -> String {
    const FOLDER: &str = "home/memory/agents/<uuid ";
    match line.split_once(FOLDER) {
        Some((head, rest)) => match rest.split_once('>') {
            Some((_, tail)) => format!("{head}home/memory/agents/<agent>{tail}"),
            None => line.to_owned(),
        },
        None => line.to_owned(),
    }
}

/// The report's lines without the expected ones, and the expected ones that did not occur.
pub fn against(report: Vec<String>, expected: &[super::expected::Expected]) -> Vec<String> {
    let mut used = vec![false; expected.len()];
    let mut out: Vec<String> = report
        .into_iter()
        .filter(|line| {
            let line = &any_agent(line);
            // Each entry stands for one line: a second like it is a difference of its own.
            let found = expected
                .iter()
                .zip(&used)
                .position(|((section, part, _), used)| {
                    !used
                        && line
                            .strip_prefix(&format!("[{section}] "))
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
    // The second line of the clone's failure, whose message ends with a newline: it goes with
    // the sync's strand.
    if line.is_empty() {
        return Some(0);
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
