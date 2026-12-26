//! The HEARTBEAT.md parser against the original's answers.

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::Cell;

use common::world::text;
use sb_contracts::daemon::daemon_types::{BaseTriggerDef, HeartbeatTriggerDef};
use sb_daemon::daemon::heartbeat_parser::{TimeConfig, parse_heartbeat_file, parse_natural_time};
use sb_js::json::{Object, Value, parse};
use sb_replay::{Case, Outcome, TempDir, number, object};

const CONFIG: TimeConfig = TimeConfig {
    morning_hour: 7.0,
    afternoon_hour: 13.0,
    evening_hour: 21.0,
};

/// A number as the script writes it into a definition: JSON has no NaN.
fn recorded(n: f64) -> Value {
    // JSON writes -0 as 0.
    if n == 0.0 {
        number(0.0)
    } else if n.is_finite() {
        number(n)
    } else {
        object([("$js", text(sb_js::number::number_to_string(n)))])
    }
}

fn opt(out: &mut Object, key: &str, value: Option<Value>) {
    if let Some(value) = value {
        out.insert(key, value);
    }
}

fn shared(out: &mut Object, base: &BaseTriggerDef) {
    opt(out, "timeout", base.timeout.map(recorded));
    opt(out, "enabled", base.enabled.map(Value::Bool));
    opt(out, "cooldown", base.cooldown.map(recorded));
}

/// A definition with its members in the order the original writes them.
fn definition(def: &HeartbeatTriggerDef) -> Value {
    let mut out = Object::new();
    let head = |out: &mut Object, kind: &str, base: &BaseTriggerDef| {
        out.insert("type", text(kind));
        out.insert("name", text(&base.name));
    };
    match def {
        HeartbeatTriggerDef::Cron(d) => {
            head(&mut out, "cron", &d.base);
            out.insert("cron", text(&d.cron));
            out.insert("action", Value::String(d.base.action.clone()));
            shared(&mut out, &d.base);
        }
        HeartbeatTriggerDef::FileWatch(d) => {
            head(&mut out, "file-watch", &d.base);
            out.insert("action", Value::String(d.base.action.clone()));
            out.insert("path", text(&d.path));
            opt(&mut out, "pattern", d.pattern.as_ref().map(text));
            opt(&mut out, "debounce", d.debounce.map(recorded));
            opt(&mut out, "recursive", d.recursive.map(Value::Bool));
            opt(
                &mut out,
                "ignore",
                d.ignore
                    .as_ref()
                    .map(|list| Value::Array(list.iter().map(text).collect())),
            );
            shared(&mut out, &d.base);
        }
        HeartbeatTriggerDef::Checklist(d) => {
            head(&mut out, "checklist", &d.base);
            out.insert("action", Value::String(d.base.action.clone()));
            let items = d.items.iter().map(|item| {
                let mut entry = Object::new();
                entry.insert("text", Value::String(item.text.clone()));
                entry.insert("checked", item.checked);
                entry.insert("priority", text(item.priority.as_str()));
                opt(&mut entry, "schedule", item.schedule.as_ref().map(text));
                opt(
                    &mut entry,
                    "multilineDescription",
                    item.multiline_description.clone().map(Value::String),
                );
                Value::Object(entry)
            });
            out.insert("items", Value::Array(items.collect()));
            shared(&mut out, &d.base);
        }
        HeartbeatTriggerDef::Webhook(d) => {
            head(&mut out, "webhook", &d.base);
            out.insert("action", Value::String(d.base.action.clone()));
            shared(&mut out, &d.base);
        }
    }
    Value::Object(out)
}

#[test]
fn files_are_read_as_the_original_reads_them() {
    let dir = TempDir::new().unwrap();
    let log = dir.join("daemon.log");
    sb_log::logger::create_logger_with_console("warn", &log, Box::new(std::io::sink())).unwrap();
    let read = Cell::new(0);
    sb_replay::assert_replay(&common::fixture("parser.json"), |case: &Case| {
        let Value::Object(input) = &case.input else {
            panic!("input");
        };
        if case.op == "time" {
            let asked = input.get("text").and_then(Value::as_str).unwrap();
            let got = parse_natural_time(&asked.to_string_lossy(), &CONFIG);
            return Outcome::ok(got.map_or(Value::Null, text));
        }
        let content = input.get("content").and_then(Value::as_str).unwrap();
        let custom = matches!(input.get("custom"), Some(Value::Bool(true)));
        let defs = parse_heartbeat_file(&content.to_string_lossy(), custom.then_some(CONFIG));
        let all = std::fs::read_to_string(&log).unwrap_or_default();
        let warnings = all.lines().skip(read.get()).map(|line| {
            let Ok(Value::Object(entry)) = &parse(line) else {
                panic!("not a log line: {line}");
            };
            entry.get("message").cloned().unwrap()
        });
        let warnings = Value::Array(warnings.collect());
        read.set(all.lines().count());
        Outcome::ok(object([
            ("defs", Value::Array(defs.iter().map(definition).collect())),
            ("warnings", warnings),
        ]))
    });
}
