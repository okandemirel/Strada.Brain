//! The logger against what the original wrote (`fixtures/sb-log/record-logger.ts`): console and
//! file bytes, ring entries, and which lines a rotation leaves in which file.

#![allow(clippy::unwrap_used)]

mod common;

use std::io::{self, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use common::{TempDir, args, check, list, packed_cases, string, utf8};
use sb_js::json::{self, Value};
use sb_js::{JsString, len16};
use sb_log::logger::{LoggerConfig, Meta, MetaValue, date_value, error_value};
use sb_log::{Level, Logger};
use sb_replay::{Case, Outcome, to_number};

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Captured {
    fn take(&self) -> String {
        String::from_utf8(std::mem::take(&mut *self.0.lock().unwrap())).unwrap()
    }
}

impl Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The value a descriptor stands for, as a caller of the port would build it.
fn real(v: &Value) -> MetaValue {
    let object = match v {
        Value::Array(items) => return items.iter().map(real).collect::<Vec<_>>().into(),
        Value::Object(o) => o,
        other => return other.clone().into(),
    };
    let keys: Vec<&JsString> = object.keys().collect();
    let special = match keys.as_slice() {
        [key] => key.to_string_lossy(),
        _ => String::new(),
    };
    let d = object.iter().next().map(|(_, d)| d);
    let null = Value::Null;
    let d = d.unwrap_or(&null);
    let at = |i: usize| &d.as_array().unwrap()[i];
    match special.as_str() {
        "$undef" => Value::Undefined.into(),
        "$num" => match utf8(d).as_str() {
            "NaN" => f64::NAN.into(),
            "-Infinity" => f64::NEG_INFINITY.into(),
            "-0" => (-0.0).into(),
            other => panic!("{other}"),
        },
        "$date" => date_value(d.as_number().unwrap_or(f64::NAN)),
        "$map" => MetaValue::Map(
            d.as_array()
                .unwrap()
                .iter()
                .map(|pair| {
                    let pair = pair.as_array().unwrap();
                    (string(&pair[0]), real(&pair[1]))
                })
                .collect(),
        ),
        "$set" => MetaValue::Set(d.as_array().unwrap().iter().map(real).collect()),
        "$rep" => utf8(at(0)).repeat(to_number(at(1)) as usize).into(),
        "$nums" => vec![1.0; to_number(d) as usize].into(),
        "$chain" => {
            let mut out = real(at(1));
            for i in 0..to_number(at(0)) as usize {
                out = if i % 2 == 1 {
                    MetaValue::Array(vec![out])
                } else {
                    MetaValue::Object([("n", out)].into_iter().collect())
                };
            }
            out
        }
        "$err" => error_value(
            string(d.get("name").unwrap()),
            string(d.get("message").unwrap()),
            d.get("stack").map(string),
            d.get("code").map(real),
            d.get("cause").map(real),
        ),
        _ => MetaValue::Object(object.iter().map(|(k, v)| (k.clone(), real(v))).collect()),
    }
}

/// The meta argument: an `Error` given as the meta is its `code`, message, stack and cause; a
/// value that is no object is no meta.
fn meta(spec: &Value) -> Option<Meta> {
    if let Some(error) = spec.get("$errmeta") {
        let mut out = Meta::new();
        for key in ["code", "message", "stack", "cause"] {
            if let Some(v) = error.get(key) {
                out.insert(key, real(v));
            }
        }
        return Some(out);
    }
    match real(spec) {
        MetaValue::Object(o) => Some(o),
        MetaValue::Array(items) => Some(
            items
                .into_iter()
                .enumerate()
                .map(|(i, v)| (i.to_string(), v))
                .collect(),
        ),
        _ => None,
    }
}

/// A message: text, or the descriptor of a long one.
fn plain(v: &Value) -> Value {
    match real(v) {
        MetaValue::Data(value) => value,
        other => panic!("not a message: {other:?}"),
    }
}

struct Session {
    logger: Logger,
    console: Captured,
    now: Arc<AtomicU64>,
    file: std::path::PathBuf,
    _dir: TempDir,
}

fn session(level: &str, name: &str, dir: TempDir) -> Session {
    let console = Captured::default();
    let now = Arc::new(AtomicU64::new(1_772_323_200_789_f64.to_bits()));
    let file = dir.path().join(name);
    let clock = now.clone();
    let logger = Logger::new(LoggerConfig {
        level: level.to_owned(),
        file: file.clone(),
        console: Box::new(console.clone()),
        clock: Box::new(move || f64::from_bits(clock.load(Ordering::Relaxed))),
        zone: Some(Box::leak(Box::new(
            sb_js::date::time_zone("America/St_Johns").unwrap(),
        ))),
    })
    .unwrap();
    Session {
        logger,
        console,
        now,
        file,
        _dir: dir,
    }
}

fn level(name: &str) -> Level {
    match name {
        "error" => Level::Error,
        "warn" => Level::Warn,
        "info" => Level::Info,
        "debug" => Level::Debug,
        other => panic!("{other}"),
    }
}

fn run_session(spec: &[Value]) -> Value {
    let s = session(&utf8(&spec[0]), "log", TempDir::new("replay"));
    let start = to_number(&spec[1]);
    let mut seen = 0;
    let calls: Vec<Value> = spec[2]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(i, call)| {
            s.now.store(
                (start + i as f64 * 86_399_123.0).to_bits(),
                Ordering::Relaxed,
            );
            let message = plain(call.get("message").unwrap());
            let level = level(&utf8(call.get("level").unwrap()));
            let threw = s
                .logger
                .log(level, string(&message), call.get("meta").and_then(meta))
                .err()
                .map_or(Value::Null, |e| {
                    format!("{:?}: {}", e.kind, e.message).into()
                });
            let ring = s.logger.ring_buffer();
            let entry = (ring.len() > seen).then(|| ring.last().unwrap().to_value());
            seen = ring.len();
            Value::Object(
                [
                    ("console", Value::from(s.console.take())),
                    (
                        "ring",
                        entry.map_or(Value::Null, |e| json::stringify(&e).unwrap().into()),
                    ),
                    ("threw", threw),
                ]
                .into_iter()
                .collect(),
            )
        })
        .collect();
    let file = std::fs::read_to_string(&s.file).unwrap();
    Value::Object(
        [("calls", Value::Array(calls)), ("file", file.into())]
            .into_iter()
            .collect(),
    )
}

fn run_rotation(spec: &[Value]) -> Value {
    let name = utf8(&spec[0]);
    let (seeded, count, numbers) = (
        to_number(&spec[1]) as usize,
        to_number(&spec[2]) as usize,
        to_number(&spec[3]) as usize,
    );
    let dir = TempDir::new("replay");
    let logs = dir.path().to_path_buf();
    if seeded > 0 {
        std::fs::write(logs.join(&name), "s".repeat(seeded)).unwrap();
    }
    let s = session("info", &name, dir);
    let payload = Value::from(vec![1.0; numbers]);
    for i in 0..count {
        let meta = [("n", payload.clone())].into_iter().collect();
        s.logger.info(format!("r{i}"), Some(meta)).unwrap();
        s.console.take();
    }
    let mut files: Vec<String> = std::fs::read_dir(&logs)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    let listing = files.into_iter().map(|f| {
        let mut bytes = std::fs::read(logs.join(&f)).unwrap();
        if f.ends_with(".gz") {
            let mut text = Vec::new();
            flate2::read::GzDecoder::new(bytes.as_slice())
                .read_to_end(&mut text)
                .unwrap();
            bytes = text;
        }
        let text = String::from_utf8(bytes).unwrap();
        let lines: Vec<Value> = text
            .split('\n')
            .filter(|l| !l.is_empty())
            .map(|l| {
                if l.starts_with('s') {
                    let at = l.find('{').unwrap_or_else(|| len16(l));
                    format!("seeded {at}").into()
                } else {
                    json::parse(l).unwrap().get("message").unwrap().clone()
                }
            })
            .collect();
        list([f.into(), lines.into(), (len16(&text) as f64).into()])
    });
    Value::Array(listing.collect())
}

/// A log file that cannot be had: the folder is made as the case says, then a logger of it.
/// What comes back is what failed, and how many lines reached the ring buffer and the console.
fn run_broken(spec: &[Value]) -> Value {
    let dir = TempDir::new("broken");
    for step in spec[0].as_array().unwrap() {
        let step = step.as_array().unwrap();
        let (kind, path) = (utf8(&step[0]), dir.path().join(utf8(&step[1])));
        match kind.as_str() {
            "file" => std::fs::write(path, "x").unwrap(),
            "sized" => std::fs::write(path, "s".repeat(to_number(&step[2]) as usize)).unwrap(),
            "dir" => std::fs::create_dir(path).unwrap(),
            "link" => {
                sb_log::node_fs::symlink(&utf8(&step[2]), path.to_str().unwrap()).unwrap();
            }
            other => panic!("{other}"),
        }
    }
    let folder = dir.path().to_string_lossy().into_owned();
    let console = Captured::default();
    let mut config = LoggerConfig::new("info", dir.path().join(utf8(&spec[1])));
    config.console = Box::new(console.clone());
    let (failed, ring) = match Logger::new(config) {
        Err(e) => (Some(e.to_string()), 0),
        Ok(logger) => {
            let failed = (0..to_number(&spec[2]) as usize).find_map(|i| {
                catch_unwind(AssertUnwindSafe(|| logger.info(format!("b{i}"), None)))
                    .err()
                    .map(|panic| *panic.downcast::<String>().unwrap())
            });
            (failed, logger.ring_buffer().len())
        }
    };
    // The recording is of a system whose `path.join` writes `/`.
    let shown = |e: String| {
        let e = e.replace(&folder, "$D");
        if cfg!(windows) {
            e.replace('\\', "/")
        } else {
            e
        }
    };
    list([
        failed.map_or(Value::Null, |e| shown(e).into()),
        (ring as f64).into(),
        (console.take().lines().count() as f64).into(),
    ])
}

fn run(case: &Case) -> Outcome {
    let a = args(case);
    Outcome::Ok(match case.op.as_str() {
        "session" => run_session(a),
        "rotation" => run_rotation(a),
        "broken" => run_broken(a),
        "ring" => {
            let s = session("info", "ring.log", TempDir::new("replay"));
            for i in 0..to_number(&a[0]) as usize {
                s.logger.info(format!("n{i}"), None).unwrap();
            }
            let ring = s.logger.ring_buffer();
            list([
                (ring.len() as f64).into(),
                ring.first().unwrap().message.clone().into(),
                ring.last().unwrap().message.clone().into(),
            ])
        }
        other => panic!("unknown op {other}"),
    })
}

/// A broken case whose log lies in a file the case made, or a link to one.
fn goes_below_a_file(case: &Case) -> bool {
    let [made, log, ..] = args(case) else {
        return false;
    };
    let mut files = Vec::new();
    for step in made.as_array().unwrap_or_default() {
        let step = step.as_array().unwrap();
        let kind = utf8(&step[0]);
        let linked = kind == "link" && files.contains(&utf8(&step[2]));
        if matches!(kind.as_str(), "file" | "sized") || linked {
            files.push(utf8(&step[1]));
        }
    }
    case.op == "broken"
        && files.iter().any(|file| {
            utf8(log)
                .rsplit_once('/')
                .is_some_and(|(dir, _)| dir == file)
        })
}

/// The declared difference: the original ends a `Date` joined to a message with the name of its
/// zone. It is taken from the expected text of the sessions that join one.
fn zone_names_left_out(cases: &mut [Case]) {
    fn without(value: &Value, seen: &mut usize) -> Value {
        match value {
            Value::String(s) => {
                let mut text = s.to_string_lossy();
                let before = *seen;
                for name in ["Standard", "Daylight"] {
                    let name = format!(" (Newfoundland {name} Time)");
                    *seen += text.matches(&name).count();
                    text = text.replace(&name, "");
                }
                // Only a text that held a name is rebuilt: others may hold lone surrogates.
                if *seen > before {
                    text.into()
                } else {
                    value.clone()
                }
            }
            Value::Array(items) => Value::Array(items.iter().map(|v| without(v, seen)).collect()),
            Value::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, v)| (k.clone(), without(v, seen)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }
    let mut seen = 0;
    for case in cases {
        if let (true, Outcome::Ok(expect)) = (
            case.name.starts_with("message joined at "),
            &mut case.expect,
        ) {
            *expect = without(expect, &mut seen);
        }
    }
    // Five dates, one of them invalid, and one in an array that is invalid: four names in the
    // console, the ring and the file of the session at `info`.
    assert_eq!(seen, 12);
}

#[test]
fn writes_what_the_original_writes() {
    // The rotation inputs are plain, the sessions packed; unpacking leaves plain text alone.
    let mut cases = packed_cases("logger.json");
    assert_eq!(cases.len(), 40);
    zone_names_left_out(&mut cases);
    // A log below a file is `ENOTDIR` to Unix's `stat` and `ENOENT`, which winston passes
    // over, to Windows'. Listed in `sb-proc/RECORD-W10-WIN1.md`.
    if cfg!(windows) {
        // Windows says `ENOENT` of a name that is too long, not `ENAMETOOLONG`.
        cases.retain(|case| !goes_below_a_file(case) && !case.name.ends_with("name too long"));
    }
    check(&cases, run);
}
