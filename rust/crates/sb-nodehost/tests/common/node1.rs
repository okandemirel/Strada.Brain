//! What the W10-NODE1 replays share.

// Each test binary uses its own part of this.
#![allow(dead_code, clippy::unwrap_used)]

use std::path::Path;

use sb_js::JsString;
use sb_js::json::{Object, Value, parse};
use sb_rt::{Task, set_timeout};

use super::TempDir;

pub fn cases() -> Value {
    recorded("cases.json")
}

/// Both files of cases: the recorder's and the held-out ones.
pub fn all_cases() -> [Value; 2] {
    [cases(), recorded("heldout.json")]
}

fn recorded(file: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-nodehost/W10-NODE1")
        .join(file);
    parse(&std::fs::read_to_string(path).unwrap()).unwrap()
}

pub fn object(value: &Value) -> &Object {
    value.as_object().unwrap()
}

pub fn member<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.as_object().and_then(|o| o.get(key))
}

pub fn text(value: &Value) -> String {
    value.as_str().map(JsString::to_string_lossy).unwrap()
}

/// [`unmask`] for a recorded outcome, spelled as Node on Windows would give it (the recording
/// was made on Linux): each of `joined` is a path the original makes with `path.join` or
/// `path.resolve`, which separate with `\` there, and in a text that is JSON the root's own
/// `\` are escaped, as `JSON.stringify` escapes them.
pub fn unmask_recorded(value: &Value, root: &str, joined: &[&str]) -> Value {
    if !cfg!(windows) {
        return unmask(value, root);
    }
    match value {
        Value::String(s) if s.to_string_lossy().contains("<root>") => {
            let mut s = s.to_string_lossy();
            for path in joined {
                s = s.replace(path, &path.replace('/', "\\"));
            }
            let is_json = s.starts_with(['[', '{']) && parse(&s).is_ok();
            let root = if is_json {
                root.replace('\\', "\\\\")
            } else {
                root.to_owned()
            };
            Value::from(s.replace("<root>", &root).as_str())
        }
        Value::Array(items) => Value::from(
            items
                .iter()
                .map(|v| unmask_recorded(v, root, joined))
                .collect::<Vec<_>>(),
        ),
        Value::Object(members) => Value::from(
            members
                .iter()
                .map(|(k, v)| (k.clone(), unmask_recorded(v, root, joined)))
                .collect::<Object>(),
        ),
        other => other.clone(),
    }
}

/// `<root>` in every text of a recorded value.
pub fn unmask(value: &Value, root: &str) -> Value {
    match value {
        Value::String(s) if s.to_string_lossy().contains("<root>") => {
            Value::from(s.to_string_lossy().replace("<root>", root).as_str())
        }
        Value::Array(items) => {
            Value::from(items.iter().map(|v| unmask(v, root)).collect::<Vec<_>>())
        }
        Value::Object(members) => Value::from(
            members
                .iter()
                .map(|(k, v)| (k.clone(), unmask(v, root)))
                .collect::<Object>(),
        ),
        other => other.clone(),
    }
}

pub fn write_files(root: &TempDir, folder: &str, files: &Value) {
    for (name, content) in object(files).iter() {
        root.write(
            &format!("{folder}{}", name.to_string_lossy()),
            &text(content),
        );
    }
}

/// Waits for a file, as long as a slow machine needs.
pub async fn wait_for(path: &str) {
    for _ in 0..12_000 {
        if Path::new(path).exists() {
            return;
        }
        let tick: Task<()> = Task::pending();
        let done = tick.clone();
        set_timeout(5.0, move || done.settle(()));
        tick.await;
    }
    panic!("no {path}");
}

/// The one logger of the process, and what it wrote since the last look.
pub struct Log {
    file: String,
    read: usize,
    _dir: TempDir,
}

impl Log {
    pub fn new() -> Self {
        let dir = TempDir::new("node1-log");
        let file = dir.at("log.txt");
        sb_log::create_logger("debug", &file).unwrap();
        Log {
            file,
            read: 0,
            _dir: dir,
        }
    }

    pub fn take(&mut self) -> Vec<Value> {
        let text = std::fs::read_to_string(&self.file).unwrap_or_default();
        let new = text.lines().skip(self.read);
        let entries = new.filter_map(|line| parse(line).ok()).collect();
        self.read = text.lines().count();
        entries
    }
}
