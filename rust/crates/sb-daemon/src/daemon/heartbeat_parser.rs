//! `daemon/heartbeat-parser.ts`: the `### ` sections of HEARTBEAT.md as trigger definitions.
//! A section that lacks a field is skipped with a warning.

use std::collections::HashSet;

use sb_contracts::daemon::daemon_types::{
    BaseTriggerDef, ChecklistItem, ChecklistPriority, ChecklistTriggerDef, CronTriggerDef,
    FileWatchTriggerDef, HeartbeatTriggerDef, WebhookTriggerDef,
};
use sb_js::number::parse_int;
use sb_js::{JsString, Regex, to_lower_case, trim, trim_units};
use sb_log::get_logger;

use crate::croner::Cron;

/// The hours the phrases of a time of day stand for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimeConfig {
    pub morning_hour: f64,
    pub afternoon_hour: f64,
    pub evening_hour: f64,
}

impl Default for TimeConfig {
    fn default() -> Self {
        TimeConfig {
            morning_hour: 9.0,
            afternoon_hour: 14.0,
            evening_hour: 18.0,
        }
    }
}

/// A regular expression written here.
fn regex(source: &str, flags: &str) -> Regex {
    match Regex::new(source, flags) {
        Ok(regex) => regex,
        Err(error) => unreachable!("/{source}/{flags}: {}", error.message),
    }
}

fn test(source: &str, text: &str) -> bool {
    regex(source, "").test(text).unwrap_or(false)
}

/// The first group of the first match.
fn group(source: &str, flags: &str, text: &str) -> Option<String> {
    let found = regex(source, flags).exec(text).ok().flatten()?;
    found.groups.into_iter().nth(1).flatten()
}

fn warn(message: String) {
    // Before the logger is created nothing is said.
    if let Ok(logger) = get_logger() {
        let _ = logger.warn(message, None);
    }
}

fn slugify(text: &str) -> String {
    let lower = to_lower_case(text);
    let mut slug = String::new();
    let mut gap = false;
    for c in lower.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if std::mem::take(&mut gap) {
                slug.push('-');
            }
            slug.push(c);
        } else {
            gap = true;
        }
    }
    if gap {
        slug.push('-');
    }
    let slug = slug.strip_prefix('-').unwrap_or(&slug);
    slug.strip_suffix('-').unwrap_or(slug).to_owned()
}

/// The value of the first `- name: value` line.
fn extract_field(lines: &[&str], name: &str) -> Option<String> {
    let source = format!("^\\s*-\\s*{name}:\\s*(.+)$");
    let mut pattern = regex(&source, "i");
    lines.iter().find_map(|line| {
        let found = pattern.exec(line).ok().flatten()?;
        let value = found.groups.get(1).cloned().flatten()?;
        Some(trim(&value).to_owned())
    })
}

/// A field that is there and not empty.
fn field(lines: &[&str], name: &str) -> Option<String> {
    extract_field(lines, name).filter(|value| !value.is_empty())
}

fn is_true(value: &str) -> bool {
    to_lower_case(value) == "true"
}

/// `timeout`, `enabled` and `cooldown`, which every type takes.
fn base(name: &str, action: &str, lines: &[&str]) -> BaseTriggerDef {
    BaseTriggerDef {
        name: name.to_owned(),
        action: action.into(),
        timeout: field(lines, "timeout").map(|t| parse_int(&t, 10) * 1000.0),
        enabled: Some(field(lines, "enabled").is_none_or(|e| is_true(&e))),
        cooldown: field(lines, "cooldown").map(|t| parse_int(&t, 10)),
    }
}

/// The cron expression a phrase such as `every morning` or `weekly on monday` stands for.
pub fn parse_natural_time(text: &str, config: &TimeConfig) -> Option<String> {
    if trim(text).is_empty() {
        return None;
    }
    let lower = to_lower_case(trim(text));
    let at = |hour: f64| format!("0 {} * * *", sb_js::number::number_to_string(hour));
    if test(r"\bevery\s+morning\b", &lower) {
        return Some(at(config.morning_hour));
    }
    if test(r"\bevery\s+afternoon\b", &lower) {
        return Some(at(config.afternoon_hour));
    }
    if test(r"\bevery\s+evening\b", &lower) {
        return Some(at(config.evening_hour));
    }
    if test(r"\bdaily\b", &lower) {
        return Some(at(config.morning_hour));
    }
    if test(r"\bevery\s+hour\b", &lower) {
        return Some("0 * * * *".to_owned());
    }
    if let Some(minutes) = group(r"\bevery\s+(\d+)\s+min(?:utes?)?\b", "", &lower) {
        return Some(format!("*/{minutes} * * * *"));
    }
    let day = group(r"\bweekly\s+on\s+(\w+)\b", "", &lower)?;
    // `DAY_MAP[word]`; a word that names a member of every object gives that member.
    let number = match day.as_str() {
        "sunday" => "0".to_owned(),
        "monday" => "1".to_owned(),
        "tuesday" => "2".to_owned(),
        "wednesday" => "3".to_owned(),
        "thursday" => "4".to_owned(),
        "friday" => "5".to_owned(),
        "saturday" => "6".to_owned(),
        "constructor" => "function Object() { [native code] }".to_owned(),
        "__proto__" => "[object Object]".to_owned(),
        _ => return None,
    };
    let hour = sb_js::number::number_to_string(config.morning_hour);
    Some(format!("0 {hour} * * {number}"))
}

fn parse_cron_section(name: &str, lines: &[&str]) -> Option<HeartbeatTriggerDef> {
    let cron = field(lines, "cron");
    let action = field(lines, "action");
    let Some(cron) = cron else {
        warn(format!(
            "HEARTBEAT.md: trigger '{name}' (cron) missing cron field, skipping"
        ));
        return None;
    };
    let Some(action) = action else {
        warn(format!(
            "HEARTBEAT.md: trigger '{name}' (cron) missing action field, skipping"
        ));
        return None;
    };
    if Cron::new(&cron, None).is_err() {
        warn(format!(
            "HEARTBEAT.md: trigger '{name}' has invalid cron expression '{cron}', skipping"
        ));
        return None;
    }
    Some(HeartbeatTriggerDef::Cron(CronTriggerDef {
        base: base(name, &action, lines),
        cron,
    }))
}

fn parse_file_watch_section(name: &str, lines: &[&str]) -> Option<HeartbeatTriggerDef> {
    let path = field(lines, "path");
    let action = field(lines, "action");
    let Some(path) = path else {
        warn(format!(
            "HEARTBEAT.md: trigger '{name}' (file-watch) missing path field, skipping"
        ));
        return None;
    };
    let Some(action) = action else {
        warn(format!(
            "HEARTBEAT.md: trigger '{name}' (file-watch) missing action field, skipping"
        ));
        return None;
    };
    let ignore = match field(lines, "ignore") {
        Some(list) => list
            .split(',')
            .map(trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        None => ["node_modules", ".git", "*.d.ts"]
            .map(str::to_owned)
            .to_vec(),
    };
    Some(HeartbeatTriggerDef::FileWatch(FileWatchTriggerDef {
        base: base(name, &action, lines),
        path,
        pattern: extract_field(lines, "pattern"),
        debounce: field(lines, "debounce").map(|t| parse_int(&t, 10)),
        recursive: Some(field(lines, "recursive").is_none_or(|r| is_true(&r))),
        ignore: Some(ignore),
    }))
}

const RED_CIRCLE: char = '\u{1F534}';
const YELLOW_CIRCLE: char = '\u{1F7E1}';
const GREEN_CIRCLE: char = '\u{1F7E2}';

fn detect_priority(text: &str) -> ChecklistPriority {
    if text.contains(RED_CIRCLE) {
        ChecklistPriority::High
    } else if text.contains(YELLOW_CIRCLE) {
        ChecklistPriority::Medium
    } else if text.contains(GREEN_CIRCLE) {
        ChecklistPriority::Low
    } else {
        ChecklistPriority::Medium
    }
}

/// Removes the markers. The original's class has no `u` flag, so it takes every UTF-16 unit of
/// the three wherever it stands, and halves of other emoji with them.
fn strip_emoji(text: &str) -> JsString {
    let marks: Vec<u16> = [RED_CIRCLE, YELLOW_CIRCLE, GREEN_CIRCLE]
        .iter()
        .collect::<String>()
        .encode_utf16()
        .collect();
    let kept: Vec<u16> = text.encode_utf16().filter(|u| !marks.contains(u)).collect();
    JsString::from_units(trim_units(&kept).to_vec())
}

/// `text` without the parenthesized phrase it ends in, and that phrase:
/// `/\(([^)]+)\)\s*$/`. Read on the units, which a lone surrogate passes through.
fn extract_time_ref(text: &JsString) -> (JsString, Option<JsString>) {
    let units = text.units();
    let space = |u: u16| char::from_u32(u32::from(u)).is_some_and(sb_js::is_js_space);
    let end = units.len() - units.iter().rev().take_while(|u| space(**u)).count();
    let found = units.get(..end).and_then(|head| {
        let (close, head) = head.split_last()?;
        if *close != u16::from(b')') {
            return None;
        }
        let from = head
            .iter()
            .rposition(|u| *u == u16::from(b')'))
            .map_or(0, |at| at + 1);
        let open = from
            + head
                .get(from..)?
                .iter()
                .position(|u| *u == u16::from(b'('))?;
        let inside = head.get(open + 1..)?;
        (!inside.is_empty()).then_some((open, inside))
    });
    let trimmed = |units: &[u16]| JsString::from_units(trim_units(units).to_vec());
    match found {
        Some((open, inside)) => (
            trimmed(units.get(..open).unwrap_or_default()),
            Some(trimmed(inside)),
        ),
        None => (trimmed(units), None),
    }
}

const CHECKBOX: &str = r"^-\s+\[([ xX])\]\s+(.+)$";

fn parse_checklist_section(
    name: &str,
    lines: &[&str],
    config: &TimeConfig,
) -> Option<HeartbeatTriggerDef> {
    let Some(action) = field(lines, "action") else {
        warn(format!(
            "HEARTBEAT.md: trigger '{name}' (checklist) missing action field, skipping"
        ));
        return None;
    };
    let base = base(name, &action, lines);
    let mut checkbox = regex(CHECKBOX, "");
    let mut continuation = regex(r"^\s{2,}\S", "");
    let mut items = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let Some(found) = checkbox.exec(trim(line)).ok().flatten() else {
            continue;
        };
        let group = |n: usize| found.groups.get(n).cloned().flatten().unwrap_or_default();
        let raw = group(2);
        let (text, phrase) = extract_time_ref(&strip_emoji(&raw));
        let schedule = phrase
            .filter(|p| !p.is_empty())
            .and_then(|p| parse_natural_time(&p.to_string_lossy(), config));

        let mut continued = Vec::new();
        for next in lines.iter().skip(i + 1) {
            let indented = continuation.test(next).unwrap_or(false)
                && !checkbox.test(trim(next)).unwrap_or(false);
            if !indented {
                break;
            }
            continued.push(trim(next));
        }

        items.push(ChecklistItem {
            text,
            checked: to_lower_case(&group(1)) == "x",
            priority: detect_priority(&raw),
            schedule,
            multiline_description: (!continued.is_empty()).then(|| continued.join("\n").into()),
        });
    }
    Some(HeartbeatTriggerDef::Checklist(ChecklistTriggerDef {
        base,
        items,
    }))
}

fn parse_webhook_section(name: &str, lines: &[&str]) -> Option<HeartbeatTriggerDef> {
    let Some(action) = field(lines, "action") else {
        warn(format!(
            "HEARTBEAT.md: trigger '{name}' (webhook) missing action field, skipping"
        ));
        return None;
    };
    Some(HeartbeatTriggerDef::Webhook(WebhookTriggerDef {
        base: base(name, &action, lines),
    }))
}

/// The triggers a HEARTBEAT.md defines, in its order. Text before the first heading is not
/// read; of two headings with one name the first that makes a trigger holds it.
pub fn parse_heartbeat_file(
    content: &str,
    time_config: Option<TimeConfig>,
) -> Vec<HeartbeatTriggerDef> {
    let mut results = Vec::new();
    if trim(content).is_empty() {
        return results;
    }
    let config = time_config.unwrap_or_default();
    let sections = regex("^### ", "m").split(content).unwrap_or_default();
    let mut seen: HashSet<String> = HashSet::new();

    for section in sections.into_iter().skip(1).map(Option::unwrap_or_default) {
        let mut lines = section.split('\n');
        let heading = trim(lines.next().unwrap_or_default());
        if heading.is_empty() {
            continue;
        }
        let name = slugify(heading);
        if name.is_empty() {
            continue;
        }
        if seen.contains(&name) {
            warn(format!(
                "HEARTBEAT.md: trigger '{name}' (heading '{heading}') duplicates an earlier section after slugify, skipping"
            ));
            continue;
        }
        let lines: Vec<&str> = lines.collect();

        // Without a `type` a `cron` field makes it a cron trigger.
        let kind = match field(&lines, "type") {
            Some(kind) => kind,
            None if field(&lines, "cron").is_some() => "cron".to_owned(),
            None => {
                warn(format!(
                    "HEARTBEAT.md: trigger '{name}' has neither type nor cron field, skipping"
                ));
                continue;
            }
        };
        let def = match kind.as_str() {
            "cron" => parse_cron_section(&name, &lines),
            "file-watch" => parse_file_watch_section(&name, &lines),
            "checklist" => parse_checklist_section(&name, &lines, &config),
            "webhook" => parse_webhook_section(&name, &lines),
            _ => {
                warn(format!(
                    "HEARTBEAT.md: trigger '{name}' has unrecognized type '{kind}', skipping"
                ));
                continue;
            }
        };
        if let Some(def) = def {
            seen.insert(name);
            results.push(def);
        }
    }
    results
}
