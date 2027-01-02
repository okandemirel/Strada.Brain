//! `scripts/eval/cache-hit-report.mjs` (owner list W11-18): how much of each kind of provider
//! call's input the provider served from its prefix cache, read from the daemon log. The log and
//! its rotated archives are only read.

use std::cmp::Ordering;
use std::collections::HashMap;

use sb_js::json::{Object, Value, parse, stringify_pretty};
use sb_js::number::{to_fixed, to_locale_string_en_us};
use sb_js::{JsString, locale_compare};
use sb_log::runtime_paths::Env;

use super::north_star_scorecard::cli::default_paths;
use super::north_star_scorecard::daemon_log::{
    PROVIDER_CALL, ReadFile, log_files, parse_log_time, read_log_file,
};
use super::north_star_scorecard::js::{ScoreError, as_string, is_str, js, prop};
use super::north_star_scorecard::sqlite_ro::exists;

pub const EXIT_PRINTED: u8 = 0;
pub const EXIT_USAGE: u8 = 2;

pub const HELP: &str = "cache-hit-report.mjs — prefix-cache hit rate per call type, from the daemon log

Usage: node scripts/eval/cache-hit-report.mjs [--log <path>] [--since <time>] [--json]

  --log <path>    the daemon log (default: LOG_FILE under the runtime home); rotated archives beside it are read too
  --since <time>  only calls logged at or after this time (\"2026-11-05 14:00:00\", local, as the log writes it)
  --json          print the report as JSON";

const NOTES: [&str; 4] = [
    "hit rate = cached / input tokens over the calls that reported usage; a call without the cache field counts as 0 cached.",
    "not measured = no call in the group carried cachedInputTokens: the provider sent no cache field, or the lines predate 2026-11-06, when a miss left none either.",
    "cache field = the provider's own field name(s) the cached share came in; - when no line named one.",
    "\"turn\" and the fallback chain's \"streaming\"/\"chat\" lines can describe the same call: do not add rows across labels.",
];

#[derive(Clone, Debug, Default)]
pub struct Args {
    pub log: Option<String>,
    pub since: Option<String>,
    pub json: bool,
    pub help: bool,
}

fn time_of(text: &str) -> f64 {
    parse_log_time(&Value::from(text))
}

/// `parseArgs`; the error is the message of a bad invocation.
pub fn parse_args(argv: &[String]) -> Result<Args, String> {
    let mut args = Args::default();
    let mut rest = argv.iter();
    while let Some(a) = rest.next() {
        if a == "--log" || a == "--since" {
            let value = rest.next().filter(|v| !v.starts_with("--"));
            let Some(value) = value else {
                return Err(format!("{a} needs a value"));
            };
            if a == "--log" {
                args.log = Some(value.clone());
            } else {
                args.since = Some(value.clone());
            }
        } else if a == "--json" {
            args.json = true;
        } else if a == "-h" || a == "--help" {
            args.help = true;
        } else {
            return Err(format!("unknown argument: {a}"));
        }
    }
    if let Some(since) = &args.since
        && !time_of(since).is_finite()
    {
        return Err(format!("--since: not a time: {since}"));
    }
    Ok(args)
}

/// A successful provider call.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub label: JsString,
    pub provider: JsString,
    pub input_tokens: Option<f64>,
    pub cached_input_tokens: Option<f64>,
    pub cache_field: Option<JsString>,
}

fn count(value: &Value) -> Option<f64> {
    value.as_number().filter(|n| n.is_finite() && *n >= 0.0)
}

/// `readProviderCalls`: every successful call in the log and its archives, oldest first, at or
/// after `since_ms` when one is given. A file that cannot be read is named, not skipped.
pub fn read_provider_calls(
    path: &str,
    since_ms: Option<f64>,
) -> Result<(Vec<ReadFile>, Vec<Call>), ScoreError> {
    let mut files = Vec::new();
    let mut calls = Vec::new();
    let marker = format!("\"{PROVIDER_CALL}\"");
    for file in log_files(path)? {
        let text = match read_log_file(&file) {
            Ok(text) => text,
            Err(cause) => {
                files.push(ReadFile {
                    path: file.path,
                    cause: Some(cause),
                });
                continue;
            }
        };
        files.push(ReadFile {
            path: file.path,
            cause: None,
        });
        for line in text.split('\n') {
            if !line.starts_with('{') || !line.contains(&marker) {
                continue;
            }
            let Ok(entry) = parse(line) else {
                continue;
            };
            if !is_str(prop(&entry, "message"), PROVIDER_CALL) {
                continue;
            }
            if let Some(since) = since_ms {
                let at = parse_log_time(prop(&entry, "timestamp"));
                if at.partial_cmp(&since).is_none_or(|o| o == Ordering::Less) {
                    continue;
                }
            }
            let named = |key: &str| as_string(prop(&entry, key)).cloned();
            calls.push(Call {
                label: named("label").unwrap_or_else(|| js!["(no label)"]),
                provider: named("provider").unwrap_or_else(|| js!["(no provider)"]),
                input_tokens: count(prop(&entry, "inputTokens")),
                cached_input_tokens: count(prop(&entry, "cachedInputTokens")),
                cache_field: named("cacheField"),
            });
        }
    }
    Ok((files, calls))
}

/// The calls of one label and provider.
#[derive(Clone, Debug)]
pub struct Group {
    pub label: JsString,
    pub provider: JsString,
    pub calls: f64,
    pub with_usage: f64,
    pub with_cache_field: f64,
    pub input_tokens: f64,
    pub cached_input_tokens: f64,
    pub cache_fields: Vec<JsString>,
    /// `None` when not measured.
    pub hit_rate: Option<f64>,
}

impl Group {
    #[must_use]
    pub fn value(&self) -> Value {
        let mut out = Object::new();
        out.insert("label", self.label.clone());
        out.insert("provider", self.provider.clone());
        out.insert("calls", self.calls);
        out.insert("withUsage", self.with_usage);
        out.insert("withCacheField", self.with_cache_field);
        out.insert("inputTokens", self.input_tokens);
        out.insert("cachedInputTokens", self.cached_input_tokens);
        out.insert(
            "cacheFields",
            self.cache_fields
                .iter()
                .cloned()
                .map(Value::String)
                .collect::<Vec<_>>(),
        );
        out.insert("hitRate", self.hit_rate.map_or(Value::Null, Value::Number));
        Value::Object(out)
    }
}

/// `cacheHitReport`.
#[must_use]
pub fn cache_hit_report(calls: &[Call]) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    let mut index: HashMap<JsString, usize> = HashMap::new();
    for call in calls {
        let key = js![call.label, "\u{0}", call.provider];
        let i = *index.entry(key).or_insert_with(|| {
            groups.push(Group {
                label: call.label.clone(),
                provider: call.provider.clone(),
                calls: 0.0,
                with_usage: 0.0,
                with_cache_field: 0.0,
                input_tokens: 0.0,
                cached_input_tokens: 0.0,
                cache_fields: Vec::new(),
                hit_rate: None,
            });
            groups.len() - 1
        });
        let Some(g) = groups.get_mut::<usize>(i) else {
            continue;
        };
        g.calls += 1.0;
        let Some(input) = call.input_tokens else {
            continue;
        };
        g.with_usage += 1.0;
        g.input_tokens += input;
        let Some(cached) = call.cached_input_tokens else {
            continue;
        };
        g.with_cache_field += 1.0;
        g.cached_input_tokens += cached;
        if let Some(field) = &call.cache_field
            && !g.cache_fields.contains(field)
        {
            g.cache_fields.push(field.clone());
        }
    }
    for g in &mut groups {
        g.cache_fields.sort_by(|a, b| a.units().cmp(b.units()));
        g.hit_rate = (g.with_cache_field > 0.0 && g.input_tokens > 0.0)
            .then(|| g.cached_input_tokens / g.input_tokens);
    }
    groups.sort_by(|a, b| {
        locale_compare(&a.label.to_string_lossy(), &b.label.to_string_lossy()).then_with(|| {
            // A difference that is not a number orders nothing.
            b.input_tokens
                .partial_cmp(&a.input_tokens)
                .unwrap_or(Ordering::Equal)
        })
    });
    groups
}

/// What the command prints.
#[derive(Clone, Debug)]
pub struct Report {
    pub log: String,
    pub since: Option<String>,
    pub files: Vec<ReadFile>,
    pub groups: Vec<Group>,
}

impl Report {
    /// The object `--json` prints, the notes included.
    #[must_use]
    pub fn value(&self) -> Value {
        let file = |f: &ReadFile| {
            let mut out = Object::new();
            out.insert("path", f.path.as_str());
            out.insert("cause", f.cause.as_deref().map_or(Value::Null, Value::from));
            Value::Object(out)
        };
        let mut out = Object::new();
        out.insert("log", self.log.as_str());
        out.insert(
            "since",
            self.since.as_deref().map_or(Value::Null, Value::from),
        );
        out.insert("files", self.files.iter().map(file).collect::<Vec<_>>());
        out.insert(
            "groups",
            self.groups.iter().map(Group::value).collect::<Vec<_>>(),
        );
        out.insert("notes", NOTES.map(Value::from).to_vec());
        Value::Object(out)
    }
}

const HEADER: [&str; 9] = [
    "label",
    "provider",
    "calls",
    "with usage",
    "with cache field",
    "input tokens",
    "cached tokens",
    "hit rate",
    "cache field",
];

/// `formatReport`.
pub fn format_report(report: &Report) -> Result<JsString, ScoreError> {
    let since = match report.since.as_deref().filter(|s| !s.is_empty()) {
        Some(since) => format!(" · since {since}"),
        None => String::new(),
    };
    let mut out = vec![js![
        "Prefix-cache hit rate by call type — ",
        report.log,
        since
    ]];
    for f in &report.files {
        if let Some(cause) = f.cause.as_deref().filter(|c| !c.is_empty()) {
            out.push(js!["could not read ", f.path, ": ", cause]);
        }
    }
    if report.groups.is_empty() {
        out.push(js![
            "no \"",
            PROVIDER_CALL,
            "\" line in ",
            report.files.len(),
            " file(s) read"
        ]);
        return Ok(sb_js::js_join(&out, "\n"));
    }
    let n = |v: f64| js![to_locale_string_en_us(v)];
    let mut rows: Vec<Vec<JsString>> = vec![HEADER.iter().map(|h| js![*h]).collect()];
    for g in &report.groups {
        let rate = match g.hit_rate {
            None => js!["not measured"],
            Some(rate) => js![to_fixed(100.0 * rate, 1)?, "%"],
        };
        let mut fields = sb_js::js_join(&g.cache_fields, ", ");
        if g.cache_fields.is_empty() {
            fields = js!["-"];
        }
        rows.push(vec![
            g.label.clone(),
            g.provider.clone(),
            n(g.calls),
            n(g.with_usage),
            n(g.with_cache_field),
            n(g.input_tokens),
            n(g.cached_input_tokens),
            rate,
            fields,
        ]);
    }
    let widths: Vec<usize> = (0..HEADER.len())
        .map(|i| {
            rows.iter()
                .map(|r| r.get(i).map_or(0, JsString::len))
                .max()
                .unwrap_or(0)
        })
        .collect();
    let render = |cells: &[JsString]| {
        let padded: Vec<JsString> = cells
            .iter()
            .zip(&widths)
            .enumerate()
            .map(|(i, (cell, &width))| {
                let pad = vec![u16::from(b' '); width.saturating_sub(cell.len())];
                let pad = JsString::from_units(pad);
                if i < 2 || i == HEADER.len() - 1 {
                    js![cell, pad]
                } else {
                    js![pad, cell]
                }
            })
            .collect();
        let line = sb_js::js_join(&padded, "  ");
        let units = line.units();
        let end = units
            .iter()
            .rposition(|&u| !sb_js::trim_units(&[u]).is_empty())
            .map_or(0, |at| at + 1);
        JsString::from_units(units.get(..end).unwrap_or_default().to_vec())
    };
    out.push(js![""]);
    out.extend(rows.iter().map(|r| render(r)));
    out.push(js![""]);
    out.extend(NOTES.iter().map(|note| js![*note]));
    Ok(sb_js::js_join(&out, "\n"))
}

/// The command.
pub fn main(
    argv: &[String],
    env: &Env,
    repo_root: &str,
    out: &mut dyn FnMut(&str),
    err: &mut dyn FnMut(&str),
) -> u8 {
    let args = match parse_args(argv) {
        Ok(args) => args,
        Err(error) => {
            err(&error);
            err(HELP);
            return EXIT_USAGE;
        }
    };
    if args.help {
        out(HELP);
        return EXIT_PRINTED;
    }
    let log = args.log.clone().unwrap_or_else(|| {
        let platform = if cfg!(windows) { "win32" } else { "linux" };
        default_paths(env, &sb_log::runtime_paths::home_dir(), repo_root, platform).log
    });
    if !exists(&log) {
        err(&format!("no daemon log at {log} (--log names another)"));
        return EXIT_USAGE;
    }
    let since = args.since.as_deref().map(time_of);
    let text = read_provider_calls(&log, since).and_then(|(files, calls)| {
        let report = Report {
            log,
            since: args.since.clone(),
            files,
            groups: cache_hit_report(&calls),
        };
        if args.json {
            Ok(stringify_pretty(&report.value(), "  ")?)
        } else {
            Ok(format_report(&report)?.to_string_lossy())
        }
    });
    match text {
        Ok(text) => {
            out(&text);
            EXIT_PRINTED
        }
        Err(error) => {
            err(&error.to_string());
            1
        }
    }
}
