//! W10-NODE1: the speech engine over [`NodeSttModules`] with stand-in packages, against what the
//! original did with the same ones (`fixtures/sb-nodehost/W10-NODE1`).

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::rc::Rc;

use common::node1::{Log, all_cases, member, object, text, unmask, unmask_recorded};
use common::{TempDir, helper_spec};
use sb_extensions::env::{EnvHost, ProcessEnv};
use sb_js::json::{Object, Value, stringify};
use sb_nodehost::helper::{Helper, HelperSpec, NodeSttModules};
use sb_proc::host::{Child, Host, Listener, ProcError, SpawnSpec};
use sb_rt::start;
use sb_speech::core::local_stt_engine::LocalSttEngine;

/// The machine, but `which` is the case's own: `execFile` without an `env` would otherwise run
/// the system's and find the system's FFmpeg.
struct Fake {
    inner: Rc<dyn Host>,
    which: String,
}

impl Host for Fake {
    fn platform(&self) -> String {
        self.inner.platform()
    }
    fn env(&self) -> Vec<(String, String)> {
        self.inner.env()
    }
    fn exec_path(&self) -> String {
        self.inner.exec_path()
    }
    fn exists(&self, path: &str) -> bool {
        self.inner.exists(path)
    }
    fn now(&self) -> f64 {
        self.inner.now()
    }
    fn spawn(&self, mut spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        if spec.file == "which" {
            spec.file.clone_from(&self.which);
        }
        self.inner.spawn(spec, listener)
    }
    fn kill(&self, pid: f64, signal: &str) -> bool {
        self.inner.kill(pid, signal)
    }
}

const AUDIO: &[u8] = b"RIFF invented audio";

/// A folder with the case's stand-in packages and the helper's script, so that `import()` finds
/// no other packages.
fn world(recorded: &Value, case: &Value) -> TempDir {
    let root = TempDir::new("node1-stt");
    let config = member(case, "config").unwrap();
    for (name, content) in object(member(recorded, "standIns").unwrap()).iter() {
        let name = name.to_string_lossy();
        let package = if name.contains("transformers") {
            "transformers"
        } else {
            "wavefile"
        };
        if member(config, package) != Some(&Value::Null) {
            root.write(&name, &text(content));
        }
    }
    root.write("config.json", &stringify(config).unwrap());
    let script = std::fs::read_to_string(helper_spec().script).unwrap();
    root.write("host.mjs", &script);
    // No FFmpeg: `which` finds nothing.
    let which = root.write("bin/which", "#!/bin/sh\nexit 1\n");
    #[cfg(unix)]
    std::fs::set_permissions(which, std::fs::Permissions::from_mode(0o755)).unwrap();
    #[cfg(windows)]
    drop(which);
    root
}

fn engine(root: &TempDir, case: &Value, helper: Helper) -> LocalSttEngine {
    let at = root.path().to_str().unwrap();
    let mut env = vec![
        ("PATH".to_owned(), root.at("bin")),
        ("HOME".to_owned(), root.at("h")),
        ("STRADA_HOME".to_owned(), root.at("h/.strada")),
        ("TMPDIR".to_owned(), at.to_owned()),
    ];
    if let Some(given) = member(case, "env") {
        for (name, value) in object(&unmask(given, at)).iter() {
            env.push((name.to_string_lossy(), text(value)));
        }
    }
    // Node does not start on Windows without it.
    if let Ok(system) = std::env::var("SystemRoot") {
        env.push(("SystemRoot".to_owned(), system));
    }
    let host = Rc::new(Fake {
        inner: EnvHost::system(ProcessEnv::from_entries(env)),
        which: root.at("bin/which"),
    });
    LocalSttEngine::new(host, Rc::new(NodeSttModules::new(helper)))
}

fn helper_in(root: &TempDir) -> Helper {
    Helper::new(HelperSpec {
        script: root.at("host.mjs"),
        ..helper_spec()
    })
}

async fn transcribe(engine: LocalSttEngine) -> Value {
    let heard = engine.transcribe_local(AUDIO, "audio/wav").await.unwrap();
    heard.map_or(Value::Null, Value::String)
}

async fn run_calls(engine: &LocalSttEngine, case: &Value) -> Vec<Value> {
    let mut results = Vec::new();
    for step in member(case, "calls").and_then(Value::as_array).unwrap() {
        let together = member(step, "together")
            .and_then(Value::as_number)
            .map_or(1, |n| n as usize);
        let calls: Vec<_> = (0..together)
            .map(|_| start(transcribe(engine.clone())))
            .collect();
        for call in calls {
            results.push(call.await);
        }
    }
    results
}

fn lines(values: &[Value]) -> Vec<String> {
    values.iter().map(|v| stringify(v).unwrap()).collect()
}

/// A log entry without what the clock and the logger add, its members in one order.
fn entries(log: &[Value]) -> Vec<String> {
    let relevant = |entry: &Value| {
        let message = member(entry, "message").map(text).unwrap_or_default();
        member(entry, "level").map(text).as_deref() != Some("debug")
            || ["STT", "wavefile", "transformers"]
                .iter()
                .any(|word| message.contains(word))
    };
    log.iter()
        .filter(|e| relevant(e))
        .map(|entry| {
            let mut members: Vec<String> = object(entry)
                .iter()
                .filter(|(k, _)| !matches!(k.to_string_lossy().as_str(), "timestamp" | "service"))
                .map(|(k, v)| format!("{}={}", k.to_string_lossy(), stringify(v).unwrap()))
                .collect();
            members.sort();
            members.join(" ")
        })
        .collect()
}

#[test]
fn every_recorded_speech_case_goes_as_it_did() {
    let mut log = Log::new();
    for recorded in all_cases() {
        replay(&recorded, &mut log);
    }
}

fn replay(recorded: &Value, log: &mut Log) {
    for (name, case) in object(member(recorded, "stt").unwrap()).iter() {
        let name = name.to_string_lossy();
        let root = world(recorded, case);
        let at = root.path().to_str().unwrap().to_owned();
        let expected = member(case, "expected").unwrap().clone();
        // The recorder's home was beside its world, this one is inside it.
        let expected = unmask_recorded(
            &home_inside(&expected),
            &at,
            &["<root>/h/.strada/models", "<root>/models"],
        );
        let case = case.clone();
        let (events_file, results) = sb_rt::run(async move {
            let engine = engine(&root, &case, helper_in(&root));
            let results = run_calls(&engine, &case).await;
            let events = std::fs::read_to_string(root.at("events.log")).unwrap_or_default();
            (events, results)
        })
        .unwrap();
        let events: Vec<Value> = events_file
            .lines()
            .map(|l| sb_js::json::parse(l).unwrap())
            .collect();
        let of = |key: &str| {
            member(&expected, key)
                .and_then(Value::as_array)
                .unwrap()
                .to_vec()
        };
        assert_eq!(lines(&results), lines(&of("results")), "{name} results");
        assert_eq!(lines(&events), lines(&of("events")), "{name} events");
        assert_eq!(entries(&log.take()), entries(&of("logs")), "{name} logs");
    }
}

fn home_inside(value: &Value) -> Value {
    match value {
        Value::String(s) if s.to_string_lossy().contains("<home>") => {
            Value::from(s.to_string_lossy().replace("<home>", "<root>").as_str())
        }
        Value::Array(items) => Value::from(items.iter().map(home_inside).collect::<Vec<_>>()),
        Value::Object(members) => Value::from(
            members
                .iter()
                .map(|(k, v)| (k.clone(), home_inside(v)))
                .collect::<Object>(),
        ),
        other => other.clone(),
    }
}
