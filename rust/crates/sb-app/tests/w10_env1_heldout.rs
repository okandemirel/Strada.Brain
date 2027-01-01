//! `rust/fixtures/sb-app/W10-ENV1/heldout.json`: a `.env` of any shape over an environment of any
//! shape, and reloads. Each case is a process of its own; what it holds after the adoption and
//! after each reload is compared with the original's `process.env`, child and clock. The map the
//! composition takes and the host `sb-config` reads must say the same.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use sb_js::json::{self, Object, Value};
use sb_log::runtime_paths::{self, Env, RuntimePathOptions};
use sb_replay::{Case, Outcome, TempDir};

const CHILD: &str = "W10_ENV1_HELDOUT_CASE";

const NAMES: [&str; 6] = [
    "HOME",
    "TMPDIR",
    "TZ",
    "STRADA_HOME",
    "DOTENV_KEY",
    "STRADA_DAEMON_ENABLED",
];

fn cases() -> Vec<Case> {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-app/W10-ENV1/heldout.json");
    sb_replay::load_here(&fixture).unwrap()
}

fn mine(name: &str) -> bool {
    name.starts_with("ZZ") || NAMES.contains(&name)
}

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_string_lossy()
}

fn texts(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .map(text)
        .collect()
}

/// The fixture writes bytes as Latin-1 text.
fn bytes(latin1: &str) -> Vec<u8> {
    latin1
        .chars()
        .map(|c| u8::try_from(u32::from(c)).unwrap())
        .collect()
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().copied().map(char::from).collect()
}

fn write_files(root: &Path, files: &Value) {
    for (name, content) in files.as_object().unwrap().iter() {
        let path = root.join(name.to_string_lossy());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let Some(content) = content.as_str().map(|c| c.to_string_lossy()) else {
            std::fs::create_dir(path).unwrap();
            continue;
        };
        if let Some(target) = content.strip_prefix('@') {
            std::os::unix::fs::symlink(target, path).unwrap();
        } else {
            let filled = content.replace("<root>", root.to_str().unwrap());
            std::fs::write(&path, bytes(&filled)).unwrap();
            if name.to_string_lossy().starts_with("bin/") {
                let mode = std::fs::Permissions::from_mode(0o755);
                std::fs::set_permissions(&path, mode).unwrap();
            }
        }
    }
}

fn view(env: &Env) -> Vec<(String, String)> {
    let mut seen: Vec<_> = env
        .iter()
        .filter(|(name, _)| mine(name))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    seen.sort();
    seen
}

fn look(prepared: &Env) -> Value {
    let values = view(&runtime_paths::process_env());
    assert_eq!(view(prepared), values, "the composition's map");
    for (name, value) in &values {
        assert_eq!(runtime_paths::env_var(name).as_ref(), Some(value), "{name}");
    }
    let mut tool = Command::new("zz-tool");
    runtime_paths::apply_env(&mut tool);
    let tool = tool.output().map_or_else(
        |_| "none".to_owned(),
        |ran| String::from_utf8(ran.stdout).unwrap(),
    );
    let spread = sb_proc::host::Host::env(&sb_proc::host::SystemHost::default());
    assert_eq!(
        view(&spread.into_iter().collect()),
        values,
        "the tools' host"
    );
    let mut command = Command::new("/usr/bin/env");
    runtime_paths::apply_env(&mut command);
    let printed = command.arg("-0").output().unwrap().stdout;
    let mut child: Vec<String> = printed
        .split(|b| *b == 0)
        .map(latin1)
        .filter(|entry| mine(entry.split('=').next().unwrap()))
        .collect();
    child.sort();
    let host = sb_config::config::config::process_host();
    assert_eq!(view(&host.env), values, "the environment of sb-config");
    assert_eq!(host.home_dir, runtime_paths::home_dir());
    // An encrypted `.env.vault` is refused where the file is loaded, not when a setting is read.
    let read = sb_config::config::config::validate_config(&Value::Null);
    assert!(read.is_ok(), "{:?}", read.err());
    let tests = Env::from([("VITEST".to_owned(), "1".to_owned())]);
    let tmp = sb_learning::agents::tool_failure_archive::tool_failure_archive_root(&tests);
    let tmp = tmp.strip_suffix("/strada-tool-failures").unwrap();
    let (id, zone) = sb_js::date::system_zone();
    assert_eq!(host.time_zone.as_deref(), id, "the zone of sb-config");
    let told = runtime_paths::env_var("TZ").is_some();
    let clock = (1e12 - sb_js::date::to_local(zone, 1e12)) / 60_000.0;
    let dotenv = runtime_paths::resolve_dotenv_path(&RuntimePathOptions::default());
    let values = values
        .iter()
        .map(|(name, value)| (name.as_str(), Value::from(value.as_str())));
    Value::Object(Object::from_iter([
        ("values", Value::Object(Object::from_iter(values))),
        (
            "child",
            Value::Array(child.iter().map(|e| Value::from(e.as_str())).collect()),
        ),
        ("tool", Value::from(tool.as_str())),
        ("homedir", Value::from(runtime_paths::home_dir().as_str())),
        ("tmpdir", Value::from(tmp)),
        (
            "zone",
            Value::from(if told { id.unwrap() } else { "not set" }),
        ),
        ("clock", Value::from(if told { clock } else { 0.0 })),
        ("dotenv", Value::from(dotenv.as_str())),
        (
            "cwd",
            Value::from(runtime_paths::safe_current_working_directory("/").as_str()),
        ),
    ]))
}

/// The case's process.
#[test]
fn child() {
    let Ok(name) = std::env::var(CHILD) else {
        return;
    };
    let root = std::env::var("W10_ENV1_HELDOUT_ROOT").unwrap();
    let case = cases().into_iter().find(|c| c.name == name).unwrap();
    let install = runtime_paths::resolve_install_root(env!("CARGO_MANIFEST_DIR"));
    let args = ["start".to_owned()];
    let out = Path::new(&root).join("out.json");
    let stopped = |error: &dyn std::fmt::Display| {
        assert!(error.to_string().contains(".env.vault"), "{error}");
        std::fs::write(&out, "\"stopped\"").unwrap();
    };
    let (_, mut prepared) =
        match sb_app::prepare_environment(runtime_paths::process_env(), &install, &args) {
            Ok(done) => done,
            Err(error) => return stopped(&error),
        };
    sb_app::environment::adopt(&prepared);
    let mut seen = vec![look(&prepared)];
    for step in case.input.get("steps").and_then(Value::as_array).unwrap() {
        write_files(Path::new(&root), step.get("files").unwrap());
        let path = runtime_paths::resolve_dotenv_path(&RuntimePathOptions::default());
        let removed = texts(step.get("removed"));
        if let Err(error) = sb_app::environment::reload(&mut prepared, &path, &removed) {
            return stopped(&error);
        }
        seen.push(look(&prepared));
    }
    let seen = json::stringify(&Value::Array(seen)).unwrap();
    std::fs::write(&out, seen).unwrap();
}

#[test]
fn a_dotenv_of_any_shape_is_laid_as_the_original_lays_it() {
    if std::env::var_os(CHILD).is_some() {
        return;
    }
    let cases = cases();
    assert_eq!(cases.len(), 33);
    let mut wrong = Vec::new();
    for case in &cases {
        let dir = TempDir::new().unwrap();
        let root = sb_log::node_fs::canonicalize(dir.path()).unwrap();
        let shown = root.to_str().unwrap();
        write_files(&root, case.input.get("files").unwrap());
        let mut run = Command::new(std::env::current_exe().unwrap());
        run.args(["--exact", "child", "--nocapture", "--test-threads=1"])
            .env_clear()
            // Windows needs this one to load its libraries and open a socket.
            .envs(
                std::env::var_os("SystemRoot")
                    .filter(|_| cfg!(windows))
                    .map(|v| ("SystemRoot", v)),
            )
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", root.join("home"))
            .env("STRADA_HOME", &root)
            .env("STRADA_SOURCE_CHECKOUT", "false")
            .env("W10_ENV1_HELDOUT_ROOT", &root)
            .env(CHILD, &case.name);
        for entry in texts(case.input.get("env")) {
            match entry.split_once('=') {
                Some((name, value)) => run.env(
                    name,
                    OsString::from_vec(bytes(&value.replace("<root>", shown))),
                ),
                None => run.env_remove(entry.strip_prefix('-').unwrap()),
            };
        }
        let output = run.output().unwrap();
        if !output.status.success() {
            let said = String::from_utf8_lossy(&output.stderr);
            wrong.push(format!("{}: {said}", case.name));
            continue;
        }
        let seen = std::fs::read_to_string(root.join("out.json")).unwrap();
        let Outcome::Ok(expected) = &case.expect else {
            panic!("{}: not a value", case.name)
        };
        let expected = json::stringify(expected).unwrap();
        if seen == "\"stopped\"" {
            if expected != seen {
                wrong.push(format!("{}: stopped", case.name));
            }
            continue;
        }
        let printed = String::from_utf8_lossy(&output.stdout).into_owned();
        // The first line follows the test runner's own words.
        let said = printed
            .lines()
            .filter_map(|line| line.find("[dotenv").and_then(|at| line.get(at..)))
            .map(Value::from);
        let got = json::stringify(&Value::Object(Object::from_iter([
            ("seen", json::parse(&seen.replace(shown, "<root>")).unwrap()),
            ("said", Value::Array(said.collect())),
        ])))
        .unwrap();
        if expected != got {
            wrong.push(format!(
                "{}:\n original {expected}\n rust     {got}",
                case.name
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
