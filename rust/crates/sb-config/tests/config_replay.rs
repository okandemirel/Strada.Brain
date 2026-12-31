//! Cases recorded from `src/config/config.ts` and its neighbours
//! (`rust/fixtures/sb-config/W2-CFG1/record.ts`).

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;

use sb_config::config::bind_host::resolve_bind_host;
use sb_config::config::config::{
    ConfigCache, ConfigError, Host, get_available_provider_names, get_provider_credential_map,
    load_config_safe, process_host, resolve_mcp_config_path, resolve_memory_db_path,
    validate_config_with, validate_project_path,
};
use sb_config::config::config_types::Config;
use sb_config::config::retired_settings::{describe_retired_setting, find_retired_settings};
use sb_config::config::scope_gate_mode::parse_scope_gate_mode;
use sb_contracts::types::index::ValidationResult;
use sb_js::json::{self, Object, Value};
use sb_log::node_fs::symlink;
use sb_log::runtime_paths::{Env, Platform};
use sb_replay::{Case, Outcome, TempDir, load_here, object, replay};

/// The folder a case is laid out in, and the warnings it collects.
/// The recordings are Linux's, where `join` writes `/`. On Windows the separators of a path that
/// starts at `marker` are read back as `/`; every other backslash is compared as it is.
fn slashed(text: String, marker: &str) -> String {
    if !cfg!(windows) {
        return text;
    }
    let mut parts = text.split(marker);
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let (path, rest) = match part.find(['"', '\'', '\n']) {
            Some(end) => part.split_at(end),
            None => (part, ""),
        };
        out.push_str(marker);
        out.push_str(&path.replace('\\', "/"));
        out.push_str(rest);
    }
    out
}

struct Sandbox {
    _dir: TempDir,
    root: String,
    warnings: Rc<RefCell<Vec<String>>>,
}

impl Sandbox {
    fn new(files: Option<&Value>) -> Self {
        let dir = TempDir::new().unwrap();
        // A real path (the temp folder of macOS is a link), which is what the loader reports.
        let root = dir.path();
        for folder in ["project", "home", "work"] {
            fs::create_dir_all(format!("{root}/{folder}")).unwrap();
        }
        fs::write(format!("{root}/afile"), "x").unwrap();
        let sandbox = Self {
            _dir: dir,
            root,
            warnings: Rc::default(),
        };
        if let Some(Value::Object(files)) = files {
            for (path, content) in files.iter() {
                let full = PathBuf::from(format!("{}/{}", sandbox.root, path.to_string_lossy()));
                let content = content.as_str().unwrap().to_string_lossy();
                fs::create_dir_all(full.parent().unwrap()).unwrap();
                if content == "<dir>" {
                    fs::create_dir_all(full).unwrap();
                } else if content == "<pipe>" {
                    let made = Command::new("mkfifo").arg(full).status().unwrap();
                    assert!(made.success());
                } else if let Some(target) = content.strip_prefix("-> ") {
                    symlink(target, full.to_str().unwrap()).unwrap();
                } else {
                    // Only a `.env` names the folder in its text.
                    let content = if path.to_string_lossy().ends_with(".env") {
                        sandbox.fill(&content)
                    } else {
                        content
                    };
                    fs::write(full, content).unwrap();
                }
            }
        }
        sandbox
    }

    fn fill(&self, text: &str) -> String {
        text.replace("<tmp>", &self.root)
    }

    fn unfill(&self, value: &Value) -> Value {
        match value {
            Value::String(s) => {
                let text = s.to_string_lossy();
                if text.contains(&self.root) {
                    Value::from(slashed(text.replace(&self.root, "<tmp>"), "<tmp>").as_str())
                } else {
                    Value::String(s.clone())
                }
            }
            Value::Array(items) => Value::Array(items.iter().map(|v| self.unfill(v)).collect()),
            Value::Object(o) => {
                Value::Object(o.iter().map(|(k, v)| (k.clone(), self.unfill(v))).collect())
            }
            other => other.clone(),
        }
    }

    fn host(&self) -> Host {
        let sink = Rc::clone(&self.warnings);
        Host {
            env: Env::new(),
            cwd: format!("{}/work", self.root),
            home_dir: format!("{}/home", self.root),
            platform: Platform::Posix,
            time_zone: Some("UTC".to_owned()),
            warnings: Rc::new(move |line| sink.borrow_mut().push(line.to_owned())),
        }
    }

    fn env(&self, value: Option<&Value>) -> Env {
        let Some(Value::Object(env)) = value else {
            return Env::new();
        };
        env.iter()
            .map(|(k, v)| {
                let v = v.as_str().unwrap().to_string_lossy();
                (k.to_string_lossy(), self.fill(&v))
            })
            .collect()
    }

    fn warned(&self) -> Value {
        strings(
            self.warnings
                .borrow_mut()
                .drain(..)
                .map(|w| self.fill_back(&w)),
        )
    }

    fn fill_back(&self, text: &str) -> String {
        slashed(text.replace(&self.root, "<tmp>"), "<tmp>")
    }

    fn load(&self, env: &Env) -> Result<Rc<Config>, ConfigError> {
        ConfigCache::default().load(Some(env), || self.host())
    }

    /// What an `Error` thrown with this message records.
    fn thrown(&self, error: &ConfigError) -> Value {
        object([
            ("name", "Error".into()),
            ("message", self.unfill(&Value::String(error.message()))),
        ])
    }
}

fn strings(items: impl IntoIterator<Item = String>) -> Value {
    Value::Array(items.into_iter().map(|s| Value::from(s.as_str())).collect())
}

fn text(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(|s| s.to_string_lossy())
}

fn leaves(value: &Value, at: &str, out: &mut Vec<(String, Value)>) {
    match value {
        Value::Object(o) if o.iter().next().is_some() => {
            for (key, item) in o.iter() {
                let key = key.to_string_lossy();
                let next = if at.is_empty() {
                    key
                } else {
                    format!("{at}.{key}")
                };
                leaves(item, &next, out);
            }
        }
        other => out.push((at.to_owned(), other.clone())),
    }
}

fn flat(value: &Value) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    leaves(value, "", &mut out);
    out
}

/// What differs from the dump of the base environment.
fn changed(base: &[(String, Value)], now: &Value) -> [(&'static str, Value); 2] {
    let now = flat(now);
    let before: BTreeMap<&str, &Value> = base.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let after: BTreeMap<&str, &Value> = now.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let mut set = Object::new();
    for (key, value) in &now {
        if before.get(key.as_str()).is_none_or(|old| *old != value) {
            set.insert(key.as_str(), value.clone());
        }
    }
    let gone = base
        .iter()
        .filter(|(k, _)| !after.contains_key(k.as_str()))
        .map(|(k, _)| k.clone());
    [("set", Value::Object(set)), ("gone", strings(gone))]
}

struct Replay {
    base: Vec<(String, Value)>,
}

impl Replay {
    fn new() -> Self {
        let sandbox = Sandbox::new(None);
        let env = Env::from([
            (
                "UNITY_PROJECT_PATH".to_owned(),
                sandbox.fill("<tmp>/project"),
            ),
            ("ANTHROPIC_API_KEY".to_owned(), "test-key".to_owned()),
        ]);
        let config = sandbox.load(&env).unwrap();
        Self {
            base: flat(&sandbox.unfill(&config.to_value())),
        }
    }

    fn loaded(&self, sandbox: &Sandbox, env: &Env) -> Value {
        let result = sandbox.load(env);
        let mut out = Object::new();
        out.insert("warnings", sandbox.warned());
        match result {
            Ok(config) => {
                for (key, value) in changed(&self.base, &sandbox.unfill(&config.to_value())) {
                    out.insert(key, value);
                }
                let credentials = get_provider_credential_map(&config)
                    .into_iter()
                    .filter_map(|(name, key)| {
                        Some(Value::Array(vec![name.into(), key?.as_str().into()]))
                    })
                    .collect();
                out.insert("credentials", Value::Array(credentials));
                out.insert("available", strings(get_available_provider_names(&config)));
            }
            Err(error) => {
                out.insert("error", sandbox.thrown(&error));
            }
        }
        Value::Object(out)
    }

    fn sweep(&self, input: &Value) -> Value {
        let sandbox = Sandbox::new(None);
        let name = text(input.get("name")).unwrap();
        let mut groups: Vec<(String, Value, Vec<Value>)> = Vec::new();
        let values = input.get("values").and_then(Value::as_array).unwrap();
        for (at, value) in values.iter().enumerate() {
            let mut env = sandbox.env(input.get("env"));
            env.insert(name.clone(), value.as_str().unwrap().to_string_lossy());
            let outcome = self.loaded(&sandbox, &env);
            let key = json::stringify(&outcome).unwrap();
            let at = Value::Number(at as f64);
            match groups.iter_mut().find(|g| g.0 == key) {
                Some(group) => group.2.push(at),
                None => groups.push((key, outcome, vec![at])),
            }
        }
        Value::Array(
            groups
                .into_iter()
                .map(|(_, outcome, at)| object([("outcome", outcome), ("at", Value::Array(at))]))
                .collect(),
        )
    }

    fn validate(&self, input: &Value) -> Value {
        let sandbox = Sandbox::new(None);
        let raw = input.get("raw").cloned().unwrap_or(Value::Undefined);
        let result = validate_config_with(&raw, &sandbox.host());
        let mut out = Object::new();
        out.insert("warnings", sandbox.warned());
        match result {
            Ok(ValidationResult::Valid { value }) => {
                let mut valid = Object::new();
                valid.insert("kind", Value::from("valid"));
                for (key, value) in changed(&self.base, &sandbox.unfill(&value.to_value())) {
                    valid.insert(key, value);
                }
                out.insert("result", Value::Object(valid));
            }
            Ok(ValidationResult::Invalid { errors }) => {
                let errors = errors
                    .into_iter()
                    .map(|e| {
                        object([
                            ("path", e.path.as_str().into()),
                            ("message", e.message.as_str().into()),
                            ("code", e.code.as_str().into()),
                        ])
                    })
                    .collect();
                out.insert(
                    "result",
                    object([("kind", "invalid".into()), ("errors", Value::Array(errors))]),
                );
            }
            Err(e) => {
                out.insert("error", sandbox.thrown(&e));
            }
        }
        Value::Object(out)
    }

    fn run(&self, case: &Case) -> Outcome {
        let input = &case.input;
        // `undefined` is written as a marker; a case's own input stands for the value itself.
        let input = &revived(input);
        match case.op.as_str() {
            "dump" => {
                let sandbox = Sandbox::new(None);
                match sandbox.load(&sandbox.env(input.get("env"))) {
                    Ok(config) => Outcome::Ok(sandbox.unfill(&config.to_value())),
                    Err(error) => Outcome::error("Error", error.to_string()),
                }
            }
            "load" => {
                let sandbox = Sandbox::new(input.get("files"));
                let env = sandbox.env(input.get("env"));
                Outcome::Ok(self.loaded(&sandbox, &env))
            }
            "sweep" => Outcome::Ok(self.sweep(input)),
            "validate" => Outcome::Ok(self.validate(input)),
            "scopeGate" => {
                let gate = parse_scope_gate_mode(text(input.get("value")).as_deref());
                let mut out = Object::new();
                out.insert("mode", Value::from(gate.mode.as_str()));
                if let Some(warning) = gate.warning {
                    out.insert("warning", Value::from(warning.as_str()));
                }
                Outcome::Ok(Value::Object(out))
            }
            "retired" => {
                let sandbox = Sandbox::new(None);
                let found = find_retired_settings(&sandbox.env(input.get("env")));
                Outcome::Ok(Value::Array(
                    found
                        .into_iter()
                        .map(|name| {
                            let said = describe_retired_setting(&name);
                            strings([name, said])
                        })
                        .collect(),
                ))
            }
            "describeRetired" => {
                Outcome::ok(describe_retired_setting(&text(input.get("name")).unwrap()).as_str())
            }
            "bindHost" => {
                let mut env = Env::new();
                if let Some(value) = text(input.get("value")) {
                    env.insert("BIND_HOST".to_owned(), value);
                }
                match resolve_bind_host(&env) {
                    Ok(host) => Outcome::ok(host.as_str()),
                    Err(e) => Outcome::error("Error", e.to_string()),
                }
            }
            "memoryPath" => {
                let sandbox = Sandbox::new(input.get("files"));
                let configured = text(input.get("configured"));
                let found = resolve_memory_db_path(
                    configured.as_deref(),
                    &sandbox.env(input.get("env")),
                    &sandbox.fill("<tmp>/other"),
                    &sandbox.host(),
                );
                let mut out = Object::new();
                out.insert("path", Value::from(found.path.as_str()));
                if let Some(kept) = found.legacy_kept {
                    out.insert("legacyKept", Value::from(kept.as_str()));
                }
                Outcome::Ok(sandbox.unfill(&Value::Object(out)))
            }
            "mcpPath" => {
                let sandbox = Sandbox::new(input.get("files"));
                let env = sandbox.env(input.get("env"));
                let path = resolve_mcp_config_path(&env, &sandbox.host());
                Outcome::ok(sandbox.fill_back(&path).as_str())
            }
            "projectPath" => {
                let sandbox = Sandbox::new(input.get("files"));
                let path = sandbox.fill(&text(input.get("path")).unwrap());
                let (kind, key, said) = match validate_project_path(&path, &sandbox.host()) {
                    Ok(real) => ("ok", "value", real),
                    Err(error) => ("err", "error", error),
                };
                Outcome::Ok(object([
                    ("kind", kind.into()),
                    (key, sandbox.fill_back(&said).as_str().into()),
                ]))
            }
            "dotenv" => Outcome::Ok(dotenv(input)),
            other => Outcome::error("op", other),
        }
    }
}

/// Names the file a process of [`probe`] writes to.
const PROBE_OUT: &str = "SB_CONFIG_PROBE_OUT";

/// The `.env` as a fresh process reads it: this test binary again, running only [`probe`].
fn dotenv(input: &Value) -> Value {
    let sandbox = Sandbox::new(input.get("files"));
    let out = format!("{}/probe.json", sandbox.root);
    let mut child = Command::new(std::env::current_exe().unwrap());
    child
        .args(["--exact", "probe", "--nocapture"])
        .current_dir(format!("{}/work", sandbox.root))
        .env_clear()
        .env(PROBE_OUT, &out);
    for (name, value) in input.get("env").and_then(Value::as_object).unwrap().iter() {
        if let Some(value) = value.as_str() {
            child.env(
                name.to_string_lossy(),
                sandbox.fill(&value.to_string_lossy()),
            );
        }
    }
    let ran = child.output().unwrap();
    assert!(ran.status.success(), "{ran:?}");
    // The test harness prints around it.
    let said = String::from_utf8(ran.stdout).unwrap();
    let said = said.lines().filter(|line| line.starts_with("[dotenv@"));
    let mut result = Object::new();
    result.insert("stdout", strings(said.map(str::to_owned)));
    let probed = json::parse(&fs::read_to_string(out).unwrap()).unwrap();
    for (key, value) in probed.as_object().unwrap().iter() {
        result.insert(key.clone(), value.clone());
    }
    sandbox.unfill(&Value::Object(result))
}

/// Does its work in the processes [`dotenv`] starts; in the suite's own there is nothing to say.
#[test]
fn probe() {
    let Ok(out) = std::env::var(PROBE_OUT) else {
        return;
    };
    let host = process_host();
    let result = match load_config_safe() {
        Ok(config) => object([
            (
                "zone",
                match config.to_value().get("quietHours").unwrap().get("timezone") {
                    Some(Value::String(zone)) => Value::String(zone.clone()),
                    _ => Value::Null,
                },
            ),
            ("agentName", config.agent_name.as_str().into()),
            ("logFile", config.log_file.as_str().into()),
            (
                "chain",
                config
                    .provider_chain
                    .as_deref()
                    .map_or(Value::Null, Value::from),
            ),
            ("dbPath", config.memory.db_path.as_str().into()),
            (
                "mcpPath",
                resolve_mcp_config_path(&host.env, &host).as_str().into(),
            ),
            (
                "servers",
                strings(config.mcp_servers.iter().map(|s| s.name.to_string_lossy())),
            ),
        ]),
        Err(error) => object([("error", error.as_str().into())]),
    };
    fs::write(out, json::stringify(&result).unwrap()).unwrap();
}

/// The input with `{"$js": "undefined"}` made `undefined` again.
fn revived(value: &Value) -> Value {
    match value {
        Value::Object(o) if o.get("$js").and_then(Value::as_str).is_some() => {
            if text(o.get("$js")).as_deref() == Some("undefined") {
                Value::Undefined
            } else {
                Value::Number(sb_replay::to_number(value))
            }
        }
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), revived(v))).collect()),
        Value::Array(items) => Value::Array(items.iter().map(revived).collect()),
        other => other.clone(),
    }
}

/// The cases whose answer only a Unix system gives, left out of the list on Windows: a world
/// with a FIFO in it, the root `/` as a path of its own, and a name longer than `NAME_MAX`.
fn unix_only(case: &Case) -> bool {
    let input = json::stringify(&case.input).unwrap();
    input.contains("<pipe>")
        || matches!(
            case.name.as_str(),
            "validate project root" | "validate project long name" | "project long name"
        )
}

/// A path below a file: `ENOTDIR` on Linux, and `ENOENT` from libuv on Windows.
fn as_windows_errors(value: &Value) -> Value {
    match value {
        // Any other text is kept as it is: a lone surrogate would not live through the copy.
        Value::String(s) if s.to_string_lossy().contains("ENOTDIR") => Value::from(
            s.to_string_lossy()
                .replace(
                    "ENOTDIR: not a directory, lstat",
                    "ENOENT: no such file or directory, lstat",
                )
                .as_str(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(as_windows_errors).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), as_windows_errors(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// A `dotenv` case starts a real process, which reads its Strada home by this system's rule:
/// `$HOME/.strada` where recorded, `%LOCALAPPDATA%\Strada` on Windows. The case and its answer
/// are read with that variable and that folder.
fn in_windows_home(value: &Value) -> Value {
    let text = json::stringify(value)
        .unwrap()
        .replace("\"HOME\"", "\"LOCALAPPDATA\"")
        .replace("HOME=", "LOCALAPPDATA=")
        .replace("/.strada/", "/Strada/");
    json::parse(&text).unwrap()
}

#[test]
fn recorded_cases_replay() {
    let fixtures = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-config/W2-CFG1"
    );
    // `SB_CASES` names another recording, drawn with another seed.
    let path = std::env::var("SB_CASES").unwrap_or_else(|_| format!("{fixtures}/cases.json"));
    let mut cases = load_here(PathBuf::from(path).as_path()).unwrap();
    assert!(!cases.is_empty(), "no cases");
    if cfg!(windows) {
        cases.retain(|case| !unix_only(case));
        for case in &mut cases {
            if case.op == "dotenv" {
                case.input = in_windows_home(&case.input);
            }
            if let Outcome::Ok(expected) = &mut case.expect {
                *expected = as_windows_errors(expected);
                if case.op == "dotenv" {
                    *expected = in_windows_home(expected);
                }
            }
        }
    }
    let world = Replay::new();
    let report = replay(&cases, |case| world.run(case));
    assert!(report.failed == 0, "{report}");
}
