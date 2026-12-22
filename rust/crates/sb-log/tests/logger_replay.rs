//! The logger against what the original wrote (`fixtures/sb-log/record-logger.ts`): console and
//! file bytes, ring entries, and which lines a rotation leaves in which file.

#![allow(clippy::unwrap_used)]

mod common;

use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use common::{args, check, list, packed_cases, string, utf8};
use sb_js::json::{self, Object, Value};
use sb_js::{JsString, len16};
use sb_log::logger::{LoggerConfig, date_value, error_value};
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
fn real(v: &Value) -> Value {
    let object = match v {
        Value::Array(items) => return Value::Array(items.iter().map(real).collect()),
        Value::Object(o) => o,
        other => return other.clone(),
    };
    let keys: Vec<&JsString> = object.keys().collect();
    let special = match keys.as_slice() {
        [key] => key.to_string_lossy(),
        _ => String::new(),
    };
    let d = object.iter().next().map(|(_, d)| d);
    let d = d.unwrap_or(&Value::Null);
    let at = |i: usize| &d.as_array().unwrap()[i];
    match special.as_str() {
        "$undef" => Value::Undefined,
        "$num" => match utf8(d).as_str() {
            "NaN" => Value::Number(f64::NAN),
            "-Infinity" => Value::Number(f64::NEG_INFINITY),
            "-0" => Value::Number(-0.0),
            other => panic!("{other}"),
        },
        "$date" => date_value(d.as_number().unwrap_or(f64::NAN)),
        "$map" => Value::Object(
            d.as_array()
                .unwrap()
                .iter()
                .map(|pair| {
                    let pair = pair.as_array().unwrap();
                    (string(&pair[0]), real(&pair[1]))
                })
                .collect(),
        ),
        "$set" => Value::Array(d.as_array().unwrap().iter().map(real).collect()),
        "$rep" => utf8(at(0)).repeat(to_number(at(1)) as usize).into(),
        "$nums" => vec![1.0; to_number(d) as usize].into(),
        "$chain" => {
            let mut out = at(1).clone();
            for i in 0..to_number(at(0)) as usize {
                out = if i % 2 == 1 {
                    Value::Array(vec![out])
                } else {
                    Value::Object([("n", out)].into_iter().collect())
                };
            }
            out
        }
        "$err" => error_value(
            string(d.get("name").unwrap()),
            string(d.get("message").unwrap()),
            d.get("stack").map(string),
            d.get("code").cloned(),
            d.get("cause").map(real),
        ),
        _ => Value::Object(object.iter().map(|(k, v)| (k.clone(), real(v))).collect()),
    }
}

/// The meta argument: an `Error` given as the meta is its `code`, message, stack and cause; a
/// value that is no object is no meta.
fn meta(spec: &Value) -> Option<Object> {
    if let Some(error) = spec.get("$errmeta") {
        let mut out = Object::new();
        for key in ["code", "message", "stack", "cause"] {
            if let Some(v) = error.get(key) {
                out.insert(key, real(v));
            }
        }
        return Some(out);
    }
    match real(spec) {
        Value::Object(o) => Some(o),
        Value::Array(items) => Some(
            items
                .into_iter()
                .enumerate()
                .map(|(i, v)| (i.to_string(), v))
                .collect(),
        ),
        _ => None,
    }
}

struct Session {
    logger: Logger,
    console: Captured,
    now: Arc<AtomicU64>,
    file: std::path::PathBuf,
    _dir: tempdir::Dir,
}

mod tempdir {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    pub struct Dir(PathBuf);

    impl Dir {
        pub fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "sb-log-replay-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

fn session(level: &str, name: &str, dir: tempdir::Dir) -> Session {
    let console = Captured::default();
    let now = Arc::new(AtomicU64::new(1_772_323_200_789_f64.to_bits()));
    let file = dir.path().join(name);
    let clock = now.clone();
    let logger = Logger::new(LoggerConfig {
        level: level.to_owned(),
        file: file.clone(),
        console: Box::new(console.clone()),
        clock: Box::new(move || f64::from_bits(clock.load(Ordering::Relaxed))),
        zone: Box::leak(Box::new(
            sb_js::date::time_zone("America/St_Johns").unwrap(),
        )),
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
    let s = session(&utf8(&spec[0]), "log", tempdir::Dir::new());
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
            let message = real(call.get("message").unwrap());
            let level = level(&utf8(call.get("level").unwrap()));
            let threw = s
                .logger
                .log(level, string(&message), call.get("meta").and_then(meta))
                .err()
                .map_or(Value::Null, |e| e.message.into());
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
    let dir = tempdir::Dir::new();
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

fn run(case: &Case) -> Outcome {
    let a = args(case);
    Outcome::Ok(match case.op.as_str() {
        "session" => run_session(a),
        "rotation" => run_rotation(a),
        "ring" => {
            let s = session("info", "ring.log", tempdir::Dir::new());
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

#[test]
fn writes_what_the_original_writes() {
    // The rotation inputs are plain, the sessions packed; unpacking leaves plain text alone.
    let cases = packed_cases("logger.json");
    assert_eq!(cases.len(), 19);
    check(&cases, run);
}
