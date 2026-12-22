//! `logger.test.ts`, the cases that need a logger of their own.

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use common::{TempDir, fake_key};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_log::logger::{LoggerConfig, Meta, MetaValue, date_value, error_value};
use sb_log::{Level, LogEntry, Logger, set_sanitization_callback};

struct Shared(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Shared {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Fixture {
    logger: Logger,
    dir: TempDir,
}

impl Fixture {
    fn new(adjust: impl FnOnce(&mut LoggerConfig)) -> Self {
        let dir = TempDir::new("logger");
        let mut config = LoggerConfig::new("info", dir.path().join("test.log"));
        config.console = Box::new(std::io::sink());
        adjust(&mut config);
        Self {
            logger: Logger::new(config).unwrap(),
            dir,
        }
    }

    fn on_disk(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("test.log")).unwrap()
    }

    fn entry(&self, message: &str) -> LogEntry {
        self.logger
            .ring_buffer()
            .into_iter()
            .find(|e| e.message.to_string_lossy().contains(message))
            .unwrap_or_else(|| panic!("no entry {message}"))
    }
}

fn meta<const N: usize>(entries: [(&str, MetaValue); N]) -> Option<Meta> {
    Some(entries.into_iter().collect())
}

fn json_of(meta: Option<&Object>) -> String {
    json::stringify(&Value::Object(meta.cloned().unwrap())).unwrap()
}

fn get<'a>(entry: &'a LogEntry, key: &str) -> &'a Value {
    entry.meta.as_ref().unwrap().get(key).unwrap()
}

#[test]
fn redacts_secrets_on_the_file_transport_not_just_the_ring_buffer() {
    let f = Fixture::new(|_| {});
    let canary = fake_key("sk-ant-api03-", "CANARYSECRETVALUE1234567890abcdefXYZ");
    let nested = Value::Object([("inner", canary.as_str())].into_iter().collect());
    f.logger
        .info(
            "provider configured",
            meta([
                ("apiKey", canary.as_str().into()),
                ("nested", nested.into()),
            ]),
        )
        .unwrap();
    f.logger
        .info(format!("bare message containing {canary} inline"), None)
        .unwrap();

    let on_disk = f.on_disk();
    assert!(!on_disk.is_empty());
    assert!(!on_disk.contains("CANARYSECRETVALUE1234567890abcdefXYZ"));
    assert!(on_disk.to_uppercase().contains("REDACTED"));
}

#[test]
fn stamps_each_ring_buffer_entry_with_its_epoch_millisecond_and_leaves_the_file_line_s_format_alone()
 {
    // 2026-03-18T10:00:10.789Z; every later read of the clock stands for a late arrival.
    let logged_at = 1_773_828_010_789.0;
    let first = AtomicBool::new(true);
    let f = Fixture::new(|config| {
        config.clock = Box::new(move || {
            if first.swap(false, Ordering::Relaxed) {
                logged_at
            } else {
                logged_at + 5_000.0
            }
        });
    });
    f.logger
        .warn("ms-stamped", meta([("chatId", "chat-1".into())]))
        .unwrap();

    let entry = f.entry("ms-stamped");
    assert_eq!(entry.timestamp_ms, logged_at);
    assert!(is_file_timestamp(&entry.timestamp), "{}", entry.timestamp);
    assert_eq!(json_of(entry.meta.as_ref()), r#"{"chatId":"chat-1"}"#);

    let on_disk = f.on_disk();
    let line = on_disk.lines().find(|l| l.contains("ms-stamped")).unwrap();
    let written = json::parse(line).unwrap();
    let mut keys: Vec<String> = written
        .as_object()
        .unwrap()
        .keys()
        .map(JsString::to_string_lossy)
        .collect();
    keys.sort();
    assert_eq!(keys, ["chatId", "level", "message", "service", "timestamp"]);
    let stamp = written.get("timestamp").and_then(Value::as_str).unwrap();
    assert!(is_file_timestamp(&stamp.to_string_lossy()));
}

/// `^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$`.
fn is_file_timestamp(text: &str) -> bool {
    sb_js::Regex::new(r"^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$", "")
        .unwrap()
        .test(text)
        .unwrap()
}

#[test]
fn sanitizes_secrets_in_ring_buffer_entries_at_write_time() {
    let f = Fixture::new(|_| {});
    let secret = "abc123def456ghi789jkl012";
    f.logger
        .info(
            format!("auth header was Authorization: Bearer {secret}"),
            None,
        )
        .unwrap();
    f.logger
        .info(
            "meta-entry",
            meta([("header", format!("Authorization: Bearer {secret}").into())]),
        )
        .unwrap();

    let message = f.entry("auth header was").message.to_string_lossy();
    assert!(message.contains("[REDACTED]"));
    assert!(!message.contains(secret));
    let serialized = json_of(f.entry("meta-entry").meta.as_ref());
    assert!(serialized.contains("[REDACTED]"));
    assert!(!serialized.contains(secret));
}

#[test]
fn preserves_meta_structure_when_sanitizing_credential_bearing_fields_bug_2() {
    let f = Fixture::new(|_| {});
    let key = fake_key("sk-", "abcdef0123456789abcdef0123");
    f.logger
        .info(
            "conn-meta",
            meta([
                ("chatId", "chat-1234".into()),
                ("conn", "host=db.internal password=hunter22longvalue".into()),
            ]),
        )
        .unwrap();
    f.logger
        .info(
            "env-meta",
            meta([
                ("chatId", "chat-5678".into()),
                ("OPENAI_API_KEY", key.as_str().into()),
            ]),
        )
        .unwrap();

    let conn = f.entry("conn-meta");
    assert!(!conn.meta.as_ref().unwrap().contains_key("_sanitizeFailed"));
    assert_eq!(*get(&conn, "chatId"), Value::from("chat-1234"));
    assert!(conn.meta.as_ref().unwrap().contains_key("conn"));
    let text = json_of(conn.meta.as_ref());
    assert!(text.contains("[REDACTED]"));
    assert!(!text.contains("hunter22longvalue"));

    let env = f.entry("env-meta");
    assert!(!env.meta.as_ref().unwrap().contains_key("_sanitizeFailed"));
    assert_eq!(*get(&env, "chatId"), Value::from("chat-5678"));
    assert!(env.meta.as_ref().unwrap().contains_key("OPENAI_API_KEY"));
    assert!(!json_of(env.meta.as_ref()).contains(&key));
}

/// A meta value is an owned tree, so the cycle of the original's case cannot be built. What is
/// left of it: a value used twice is written twice, and nesting without end, the way a cycle
/// recurses, is cut and throws nothing.
#[test]
fn survives_circular_meta_instead_of_throwing_into_the_caller() {
    let f = Fixture::new(|_| {});
    let shared = Value::Object([("k", "v")].into_iter().collect());
    let mut deep = Value::from("bottom");
    for _ in 0..4000 {
        deep = Value::Object([("self", deep)].into_iter().collect());
    }
    let logged = f.logger.info(
        "circ-meta",
        meta([
            ("circ", deep.into()),
            ("a", shared.clone().into()),
            ("b", shared.clone().into()),
        ]),
    );
    assert_eq!(logged, Ok(()));

    let entry = f.entry("circ-meta");
    assert_eq!(*get(&entry, "b"), shared);
    assert!(json_of(entry.meta.as_ref()).contains("[Depth]"));
}

#[test]
fn keeps_dates_errors_and_maps_instead_of_logging() {
    let f = Fixture::new(|_| {});
    let error = error_value(
        "Error",
        "boom",
        Some("Error: boom\n    at test".into()),
        Some("EBOOM".into()),
        None,
    );
    let map = Value::Object([("k", "v")].into_iter().collect());
    f.logger
        .info(
            "typed-meta",
            meta([("at", date_value(0.0)), ("error", error), ("m", map.into())]),
        )
        .unwrap();

    let entry = f.entry("typed-meta");
    assert_eq!(*get(&entry, "at"), Value::from("1970-01-01T00:00:00.000Z"));
    let error = get(&entry, "error");
    for (key, expected) in [("name", "Error"), ("message", "boom"), ("code", "EBOOM")] {
        assert_eq!(error.get(key), Some(&Value::from(expected)));
    }
    let stack = error.get("stack").and_then(Value::as_str).unwrap();
    assert!(stack.to_string_lossy().contains("boom"));
    assert_eq!(json_of(get(&entry, "m").as_object()), r#"{"k":"v"}"#);
}

#[test]
fn does_not_silently_cut_long_values_at_the_tool_output_cap() {
    let f = Fixture::new(|_| {});
    let body = format!("{}END-OF-BODY", "a".repeat(20_000));
    f.logger
        .info("long-meta", meta([("body", body.into())]))
        .unwrap();

    let on_disk = f.on_disk();
    assert!(on_disk.contains("END-OF-BODY"));
    assert!(!on_disk.contains("(truncated)"));
}

/// The original's case reads a getter under the meta; an owned value has none. What the early
/// return keeps a filtered-out line from is the clock and every sink.
#[test]
fn a_filtered_out_call_reads_no_clock_and_reaches_no_sink() {
    let reads = Arc::new(AtomicU64::new(0));
    let counted = reads.clone();
    let f = Fixture::new(|config| {
        config.clock = Box::new(move || counted.fetch_add(1, Ordering::Relaxed) as f64);
    });
    let token = meta([("detail", "token=abcdefghijklmnopqrstuvwxyz".into())]);
    f.logger.debug("suppressed", token).unwrap();

    assert_eq!(reads.load(Ordering::Relaxed), 0);
    assert_eq!(f.on_disk(), "");
    assert!(f.logger.ring_buffer().is_empty());
}

#[test]
fn keeps_a_line_whose_meta_says_exception_true_from_every_sink() {
    let console = Arc::new(Mutex::new(Vec::new()));
    let printed = console.clone();
    let f = Fixture::new(|config| config.console = Box::new(Shared(printed)));
    f.logger
        .error("request failed", meta([("exception", true.into())]))
        .unwrap();
    assert!(console.lock().unwrap().is_empty());
    assert_eq!(f.on_disk(), "");
    assert!(f.logger.ring_buffer().is_empty());

    f.logger
        .error("request failed", meta([("exception", "true".into())]))
        .unwrap();
    assert_eq!(f.logger.ring_buffer().len(), 1);
}

#[test]
fn throws_for_a_message_that_has_no_text_at_every_level() {
    let f = Fixture::new(|_| {});
    let no_text = Value::Object([("toString", "x")].into_iter().collect());
    for level in [Level::Info, Level::Debug] {
        let thrown = f
            .logger
            .log(level, "m", meta([("message", no_text.clone().into())]))
            .unwrap_err();
        assert_eq!(thrown.message, "Cannot convert object to primitive value");
    }
    assert!(f.logger.ring_buffer().is_empty());
}

#[test]
fn keeps_the_ring_buffer_in_the_order_of_its_times_across_threads() {
    let next = Arc::new(AtomicU64::new(0));
    let clock = next.clone();
    let f = Fixture::new(|config| {
        config.clock = Box::new(move || clock.fetch_add(1, Ordering::Relaxed) as f64);
    });
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                for i in 0..200 {
                    // Lines of unequal cost, so that a later one can be ready first.
                    let body = "key ".repeat(if i % 3 == 0 { 400 } else { 1 });
                    f.logger.info(body, None).unwrap();
                }
            });
        }
    });
    let times: Vec<f64> = f
        .logger
        .ring_buffer()
        .iter()
        .map(|e| e.timestamp_ms)
        .collect();
    assert_eq!(times.len(), 500);
    assert!(times.windows(2).all(|w| w[0] < w[1]), "out of order");
}

/// The original dies of this; here the call panics once and the file takes no more lines.
#[test]
fn panics_once_when_a_full_log_cannot_be_compressed() {
    let dir = TempDir::new("logger");
    let file = dir.path().join("test.log");
    std::fs::write(&file, "s".repeat(10 * 1024 * 1024 - 1)).unwrap();
    std::fs::create_dir(dir.path().join("test.log.gz")).unwrap();
    let mut config = LoggerConfig::new("info", file.clone());
    config.console = Box::new(std::io::sink());
    let logger = Logger::new(config).unwrap();

    let panic = catch_unwind(AssertUnwindSafe(|| logger.info("first", None))).unwrap_err();
    let said = panic.downcast::<String>().unwrap();
    assert!(said.starts_with("EISDIR: illegal operation on a directory, open '"));
    let size = std::fs::metadata(&file).unwrap().len();
    logger.info("second", None).unwrap();
    assert_eq!(std::fs::metadata(&file).unwrap().len(), size);
    assert_eq!(logger.ring_buffer().len(), 2);
}

thread_local! {
    static EVENTS: Cell<usize> = const { Cell::new(0) };
}

#[test]
fn does_not_fire_the_sanitization_metric_callback_from_the_ring_buffer_path_bug_3() {
    // Counted for this thread only: other tests of this binary redact on theirs.
    set_sanitization_callback(Some(Arc::new(|_| EVENTS.set(EVENTS.get() + 1))));
    let f = Fixture::new(|_| {});
    let secret = "abc123def456ghi789jkl012";
    f.logger
        .info(format!("ringbuffer Authorization: Bearer {secret}"), None)
        .unwrap();

    let message = f.entry("ringbuffer").message.to_string_lossy();
    assert!(message.contains("[REDACTED]"));
    assert!(!message.contains(secret));
    assert_eq!(EVENTS.get(), 0);
    set_sanitization_callback(None);
}
