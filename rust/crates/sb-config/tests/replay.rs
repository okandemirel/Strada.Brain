//! Cases recorded from `src/config/presets.ts`, `src/common/setup-env-persistence.ts` and
//! `dotenv.parse` (`rust/fixtures/sb-config/record-env.ts`).

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use sb_config::env_file::{
    EnvFileError, EnvUpdateEntry, LockTimings, MergeEnvResult, PersistSetupOptions,
    describe_effective_budget, format_env_value, merge_env_content, parse_env_lines, persist_setup,
    redact_effective_config,
};
use sb_config::presets::{ModelOption, get_preset, get_provider_models, list_presets};
use sb_js::Regex;
use sb_js::json::{self, Object, Value};
use sb_log::node_fs::{mode_of, set_mode, symlink};
use sb_log::node_process::host_name;
use sb_replay::{Case, Outcome, TempDir, load_here, object, replay};

const DEAD: u32 = 0x7fff_fffe;

fn text(value: Option<&Value>) -> String {
    value.and_then(Value::as_str).unwrap().to_string_lossy()
}

fn texts(value: Option<&Value>) -> Vec<String> {
    let items = value.and_then(Value::as_array).unwrap();
    items.iter().map(|v| text(Some(v))).collect()
}

fn list(items: Vec<String>) -> Value {
    Value::Array(items.into_iter().map(Value::from).collect())
}

fn merged(result: MergeEnvResult) -> [(&'static str, Value); 5] {
    [
        ("content", result.content.into()),
        ("replaced", list(result.replaced)),
        ("added", list(result.added)),
        ("removed", list(result.removed)),
        ("preserved", list(result.preserved)),
    ]
}

fn thrown(e: EnvFileError) -> Outcome {
    Outcome::error(e.name(), e.to_string())
}

fn options(owned: Vec<String>, defaults: Vec<String>) -> PersistSetupOptions {
    PersistSetupOptions {
        owned_keys: owned,
        default_keys: defaults,
        ..PersistSetupOptions::default()
    }
}

fn filled(content: &str) -> String {
    content
        .replace("<pid>", &std::process::id().to_string())
        .replace("<dead>", &DEAD.to_string())
        .replace("<host>", &host_name())
}

fn unfilled(content: &str) -> String {
    let pid = std::process::id();
    content
        .replace(&host_name(), "<host>")
        .replace(&format!("\"pid\":{pid}"), "\"pid\":<pid>")
        .replace(&format!("\"pid\":\"{pid}\""), "\"pid\":\"<pid>\"")
        .replace(&format!("\"pid\":{DEAD}"), "\"pid\":<dead>")
}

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

fn clean(message: &str, dir: &str) -> String {
    let pid = std::process::id();
    let message = slashed(message.replace(dir, "<dir>"), "<dir>")
        .replace(&format!("pid {pid} "), "pid <pid> ")
        .replace(&format!("pid {DEAD} "), "pid <dead> ")
        .replace(&host_name(), "<host>");
    let mut tmp = Regex::new(r"\.env\.\d+\.\d+\.\d+\.[0-9a-f]{8}\.tmp", "g").unwrap();
    tmp.replace(&message, ".env.<tmp>.tmp").unwrap()
}

fn snapshot(dir: &str, under: &str, out: &mut BTreeMap<String, Value>) {
    for entry in fs::read_dir(format!("{dir}/{under}")).unwrap() {
        let entry = entry.unwrap();
        let file = entry.file_name().to_string_lossy().into_owned();
        let name = if under.is_empty() {
            file
        } else {
            format!("{under}/{file}")
        };
        let kind = entry.file_type().unwrap();
        let full = format!("{dir}/{name}");
        let found = if kind.is_symlink() {
            Value::from("link")
        } else if kind.is_dir() {
            snapshot(dir, &name, out);
            Value::from("dir")
        } else {
            let content = String::from_utf8_lossy(&fs::read(&full).unwrap()).into_owned();
            let mode = mode_of(&fs::metadata(&full).unwrap()) & 0o777;
            Value::Array(vec![
                unfilled(&content).into(),
                Value::Number(f64::from(mode)),
            ])
        };
        out.insert(clean(&name, dir), found);
    }
}

fn keys(setup: &Value, name: &str) -> Vec<(String, Value)> {
    let Some(Value::Object(found)) = setup.get(name) else {
        return Vec::new();
    };
    found
        .iter()
        .map(|(k, v)| (k.to_string_lossy(), v.clone()))
        .collect()
}

/// One `persistSetup` on a folder laid out as the case says.
fn persist(setup: &Value) -> Value {
    let dir = TempDir::new().unwrap();
    for (path, content) in keys(setup, "files") {
        let content = text(Some(&content));
        let full = dir.join(&path);
        if content == "dir" {
            fs::create_dir_all(&full).unwrap();
        } else if let Some(target) = content.strip_prefix("-> ") {
            symlink(target, &full).unwrap();
        } else {
            fs::write(&full, filled(&content)).unwrap();
            set_mode(&full, 0o644).unwrap();
        }
    }
    for (path, seconds) in keys(setup, "mtimes") {
        let at = UNIX_EPOCH + Duration::from_secs(seconds.as_number().unwrap() as u64);
        let file = fs::File::options()
            .write(true)
            .open(dir.join(&path))
            .unwrap();
        file.set_modified(at).unwrap();
    }
    let modes = keys(setup, "modes");
    for (path, mode) in &modes {
        set_mode(dir.join(path), mode.as_number().unwrap() as u32).unwrap();
    }

    let lines = texts(setup.get("lines"));
    let optional = |name: &str| setup.get(name).map_or_else(Vec::new, |v| texts(Some(v)));
    let mut options = options(optional("owned"), optional("defaults"));
    let timing = |name: &str| setup.get(name).and_then(Value::as_number);
    let defaults = LockTimings::default();
    options.lock = LockTimings {
        timeout_ms: timing("timeoutMs").unwrap_or(defaults.timeout_ms),
        stale_ms: timing("staleMs").unwrap_or(defaults.stale_ms),
        ..defaults
    };
    let at = setup
        .get("at")
        .map_or_else(|| ".env".to_owned(), |v| text(Some(v)));

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let outcome = match runtime.block_on(persist_setup(&dir.join(&at), &lines, &options)) {
        Ok(saved) => {
            let mut result = Object::new();
            result.insert("envPath", clean(&saved.env_path, &dir.path()));
            result.insert("effective", Value::Object(saved.effective));
            result.insert("diskMatchesCommit", saved.disk_matches_commit);
            for (key, value) in merged(saved.merge) {
                result.insert(key, value);
            }
            object([("result", Value::Object(result))])
        }
        Err(e) => object([(
            "error",
            list(vec![e.name(), clean(&e.to_string(), &dir.path())]),
        )]),
    };

    for (path, _) in &modes {
        set_mode(dir.join(path), 0o755).unwrap();
    }
    let mut after = BTreeMap::new();
    snapshot(&dir.path(), "", &mut after);
    let after: Object = after.into_iter().collect();
    object([("outcome", outcome), ("after", Value::Object(after))])
}

/// A long text recorded as the pieces it is made of and how often each stands.
fn repeated(recipe: &Value) -> String {
    let piece = |pair: &Value| {
        let pair = pair.as_array().unwrap();
        let count = pair.get(1).and_then(Value::as_number).unwrap();
        text(pair.first()).repeat(count as usize)
    };
    recipe.as_array().unwrap().iter().map(piece).collect()
}

fn run(case: &Case) -> Outcome {
    let input = case.input.as_array().unwrap();
    let first = input.first();
    let second = input.get(1);
    match case.op.as_str() {
        "listPresets" => Outcome::ok(Value::Array(
            list_presets().iter().map(|p| p.to_value()).collect(),
        )),
        "getPreset" => {
            Outcome::Ok(get_preset(&text(first)).map_or(Value::Undefined, |p| p.to_value()))
        }
        "getProviderModels" => Outcome::ok(Value::Array(
            get_provider_models(&text(first))
                .iter()
                .map(ModelOption::to_value)
                .collect(),
        )),
        "dotenv" => match sb_config::dotenv::parse(&text(first)) {
            Ok(parsed) => Outcome::ok(Value::Object(parsed)),
            Err(e) => e.into(),
        },
        "format" => {
            let value = first.and_then(Value::as_str).map(|v| v.to_string_lossy());
            match format_env_value(value.as_deref()) {
                Ok(quoted) => Outcome::ok(quoted),
                Err(e) => thrown(e),
            }
        }
        "parseLines" => {
            let entries = parse_env_lines(&texts(first)).unwrap();
            Outcome::ok(Value::Array(
                entries
                    .into_iter()
                    .map(|e| object([("key", e.key.into()), ("line", e.line.into())]))
                    .collect(),
            ))
        }
        "merge" => {
            let defaults = match input.get(3) {
                Some(Value::Null) => Vec::new(),
                other => texts(other),
            };
            let options = options(texts(input.get(2)), defaults);
            let entries = parse_env_lines(&texts(second)).unwrap();
            let result = merge_env_content(&text(first), &entries, &options).unwrap();
            Outcome::ok(object(merged(result)))
        }
        "mergeEntries" => {
            let entries: Vec<EnvUpdateEntry> = second
                .and_then(Value::as_array)
                .unwrap()
                .iter()
                .map(|e| EnvUpdateEntry {
                    key: text(e.get("key")),
                    line: text(e.get("line")),
                })
                .collect();
            let options = options(vec!["B".to_owned()], Vec::new());
            let result = merge_env_content(&text(first), &entries, &options).unwrap();
            Outcome::ok(object(merged(result)))
        }
        "mergeBig" => {
            let existing = repeated(first.unwrap());
            let entries = parse_env_lines(&["B=2"]).unwrap();
            match merge_env_content(&existing, &entries, &options(Vec::new(), Vec::new())) {
                Ok(mut result) => {
                    let length = sb_js::len16(&std::mem::take(&mut result.content));
                    let mut fields = merged(result);
                    fields[0].1 = sb_replay::number(length as f64);
                    Outcome::ok(object(fields))
                }
                Err(e) => thrown(e),
            }
        }
        "budget" => {
            let Some(Value::Object(effective)) = first else {
                panic!("no configuration");
            };
            let budget = match describe_effective_budget(effective) {
                Ok(budget) => budget,
                Err(e) => return e.into(),
            };
            Outcome::ok(object([
                (
                    "dailyUsd",
                    budget.daily_usd.map_or(Value::Null, sb_replay::number),
                ),
                ("unlimited", budget.unlimited.into()),
                ("display", budget.display.into()),
            ]))
        }
        "redact" => {
            let Some(Value::Object(effective)) = first else {
                panic!("no configuration");
            };
            let shown = match second {
                Some(Value::Null) => None,
                other => Some(texts(other)),
            };
            let shown: Option<Vec<&str>> = shown
                .as_ref()
                .map(|keys| keys.iter().map(String::as_str).collect());
            match redact_effective_config(effective, shown.as_deref()) {
                Ok(redacted) => Outcome::ok(Value::Object(redacted)),
                Err(e) => e.into(),
            }
        }
        "persist" => Outcome::ok(persist(first.unwrap())),
        other => panic!("no operation {other}"),
    }
}

/// Root opens files whatever their mode says, and the original as root does too: two cases need
/// a file and a folder that refuse. This thread gives that privilege up for the replay.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn file_modes_hold() {
    #[repr(C)]
    struct Header {
        version: u32,
        pid: i32,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Data {
        effective: u32,
        permitted: u32,
        inheritable: u32,
    }
    const VERSION_3: u32 = 0x2008_0522;
    // CAP_DAC_OVERRIDE and CAP_DAC_READ_SEARCH.
    const OVERRIDE: u32 = (1 << 1) | (1 << 2);
    let mut header = Header {
        version: VERSION_3,
        pid: 0,
    };
    let mut data = [Data::default(); 2];
    // SAFETY: the header and the two data words are those version 3 of the call reads and writes.
    let got = unsafe { libc::syscall(libc::SYS_capget, &raw mut header, data.as_mut_ptr()) };
    assert_eq!(got, 0, "capget: {}", std::io::Error::last_os_error());
    data[0].effective &= !OVERRIDE;
    // SAFETY: as above; only this thread's effective set is narrowed.
    let set = unsafe { libc::syscall(libc::SYS_capset, &raw mut header, data.as_ptr()) };
    assert_eq!(set, 0, "capset: {}", std::io::Error::last_os_error());
}

/// `value` with the mode of each `[content, mode]` below an `after` key as Windows reports it.
fn as_windows_modes(value: &Value, after: bool) -> Value {
    match value {
        Value::Array(items) => match items.as_slice() {
            [content @ Value::String(_), Value::Number(_)] if after => {
                Value::Array(vec![content.clone(), Value::Number(f64::from(0o666))])
            }
            _ => Value::Array(items.iter().map(|v| as_windows_modes(v, after)).collect()),
        },
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| {
                    let after = after || k.to_string_lossy() == "after";
                    (k.clone(), as_windows_modes(v, after))
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The saves whose answer only a Unix system gives, left out of the list on Windows: a file or
/// folder closed by its mode bits, and a lock held by process -1, which is every process there
/// and none on Windows.
fn unix_only(case: &Case) -> bool {
    let input = json::stringify(&case.input).unwrap();
    case.op == "persist" && (input.contains("\"modes\":") || input.contains("\\\"pid\\\":-1"))
}

/// A path below a file: `ENOTDIR` on Linux, and `ENOENT` from libuv on Windows.
fn as_windows_errors(value: &Value) -> Value {
    match value {
        // Any other text is kept as it is: a lone surrogate would not live through the copy.
        Value::String(s) if s.to_string_lossy().contains("ENOTDIR") => Value::from(
            s.to_string_lossy()
                .replace(
                    "ENOTDIR: not a directory, open",
                    "ENOENT: no such file or directory, open",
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

#[test]
fn the_recorded_cases_of_the_original_replay_equal() {
    #[cfg(target_os = "linux")]
    file_modes_hold();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-config/env.json");
    let mut cases = load_here(&fixture).unwrap();
    assert_eq!(cases.len(), 4607);
    // The recording holds Linux's mode bits. Windows has none: there Node's `stat` says 0o666
    // of every file that is not read-only, and no case here makes one so.
    if cfg!(windows) {
        cases.retain(|case| !unix_only(case));
        assert_eq!(cases.len(), 4603);
        for case in &mut cases {
            if let Outcome::Ok(expected) = &mut case.expect {
                *expected = as_windows_errors(&as_windows_modes(expected, false));
            }
        }
    }
    let count = cases.len();
    let report = replay(&cases, run);
    assert!(report.failed == 0, "{report}");
    assert_eq!(report.total, count, "{report}");
}
