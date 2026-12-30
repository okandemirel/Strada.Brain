//! The process's logger, writing to a file that is read as it grows.

use std::cell::Cell;
use std::io::{Read, Seek};
use std::rc::Rc;

use serde_json::{Value, json};

use crate::common::TempDir;

#[derive(Clone)]
pub struct Log {
    dir: Rc<TempDir>,
    read: Rc<Cell<u64>>,
}

impl Log {
    pub fn new() -> Self {
        let dir = TempDir::new("strada-web4-log-");
        sb_log::logger::create_logger_with_console(
            "debug",
            &dir.join("test.log"),
            Box::new(std::io::sink()),
        )
        .unwrap();
        Self {
            dir: Rc::new(dir),
            read: Rc::default(),
        }
    }

    /// The lines since the last call, as the recording holds them: `[level, message, meta?]`.
    pub fn take(&self) -> Vec<Value> {
        let mut file = std::fs::File::open(self.dir.join("test.log")).unwrap();
        file.seek(std::io::SeekFrom::Start(self.read.get()))
            .unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        self.read.set(self.read.get() + text.len() as u64);
        text.lines().map(entry).collect()
    }
}

/// A line of the script's own, as it is.
pub fn note(entry: &Value) {
    let mut meta = sb_log::Meta::new();
    meta.insert("call", entry.to_string().as_str());
    let _ = sb_log::get_logger_safe().info("handler", Some(meta));
}

fn entry(line: &str) -> Value {
    let Value::Object(mut meta) = serde_json::from_str(line).unwrap() else {
        panic!("{line}");
    };
    let level = meta.remove("level").unwrap();
    let message = meta.remove("message").unwrap();
    meta.remove("timestamp");
    meta.remove("service");
    if message == "handler" {
        return serde_json::from_str(meta["call"].as_str().unwrap()).unwrap();
    }
    if meta.contains_key("clientId") {
        meta.insert("clientId".into(), json!("ID"));
    }
    if meta.is_empty() {
        json!([level, message])
    } else {
        json!([level, message, meta])
    }
}
