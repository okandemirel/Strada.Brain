//! `rust/fixtures/sb-app/W10-ENV1/env.json`: what each reader of the original sees of a key that
//! is set in the process environment, in `.env`, in both, or empty. Each case is a process of its
//! own, started with the case's environment, which prepares and adopts the environment as the
//! program does and then asks the Rust readers.

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::Command;

use sb_js::json::{self, Object, Value};
use sb_log::runtime_paths::{self, Env};
use sb_replay::TempDir;
use sb_replay::{Case, Outcome};

const CHILD: &str = "W10_ENV1_OUT";

fn fixture() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-app/W10-ENV1/env.json")
}

fn keys(case: &Case) -> Vec<String> {
    let Outcome::Ok(seen) = &case.expect else {
        panic!("{}: not a value", case.name)
    };
    let values = seen.get("values").and_then(Value::as_object).unwrap();
    values.iter().map(|(k, _)| k.to_string_lossy()).collect()
}

fn text(value: Option<String>) -> Value {
    value.map_or(Value::Null, |v| Value::from(v.as_str()))
}

fn entries(case: &Case, part: &str) -> Vec<(String, String)> {
    let Some(map) = case.input.get(part).and_then(Value::as_object) else {
        panic!("{}: no {part}", case.name)
    };
    map.iter()
        .map(|(k, v)| (k.to_string_lossy(), v.as_str().unwrap().to_string_lossy()))
        .collect()
}

/// A child that inherits, as the product starts one.
fn shell() -> Command {
    let mut command = Command::new("sh");
    runtime_paths::apply_env(&mut command);
    command
}

fn written(value: &Value) -> String {
    json::stringify(value).unwrap()
}

/// What this process's readers answer.
fn ask(keys: &[String], prepared: &Env) -> Value {
    let values: Vec<(&str, Value)> = keys
        .iter()
        .map(|key| {
            let read = runtime_paths::env_var(key);
            // The map the composition takes, and the environment children inherit, agree.
            assert_eq!(
                prepared.get(key.as_str()),
                read.as_ref(),
                "{key} in the map"
            );
            let listed = runtime_paths::process_env();
            assert_eq!(listed.get(key.as_str()), read.as_ref(), "{key} for a copy");
            (key.as_str(), text(read))
        })
        .collect();
    let env = |name: &str| runtime_paths::env_var(name);
    let home = runtime_paths::env_var("HOME").map(|_| runtime_paths::home_dir());
    let zone = runtime_paths::env_var("TZ")
        .filter(|tz| !tz.is_empty())
        .and_then(|_| sb_js::date::system_zone().0.map(str::to_owned));
    // What `sb-config` makes of the process after the adoption.
    let host = sb_config::config::config::process_host();
    if home.is_some() {
        assert_eq!(Some(&host.home_dir), home.as_ref(), "process_host home");
    }
    if zone.is_some() {
        assert_eq!(host.time_zone, zone, "process_host zone");
    }
    let ca = runtime_paths::startup_env_var_os("NODE_EXTRA_CA_CERTS")
        .filter(|path| !path.is_empty())
        .map(|path| {
            let path = path.to_string_lossy().into_owned();
            Value::from(if path.ends_with("p.pem") { "p" } else { "d" })
        });
    let child = shell()
        .args([
            "-c",
            r#"printf "%s|%s|%s" "${OPENAI_MODEL-unset}" "${SOUL_FILE-unset}" "${TMPDIR-unset}""#,
        ])
        .output()
        .unwrap();
    let excludes = sb_workspace::agents::multi::lease_copy_excludes::workspace_copy_excludes(&env);
    let proxy = match sb_net::common::env_proxy::env_proxy_settings(&env) {
        sb_net::common::env_proxy::EnvProxySetup::None => "none",
        sb_net::common::env_proxy::EnvProxySetup::Node => "node",
        sb_net::common::env_proxy::EnvProxySetup::Installed { .. } => "installed",
        other => panic!("not a settings answer: {other:?}"),
    };
    let budget = sb_engine::agent_core::engine::setup::prompt::vault_context_budget_tokens(
        runtime_paths::env_var("VAULT_CONTEXT_BUDGET_TOKENS").as_deref(),
    );
    let prompt_max =
        *sb_codeintel::intelligence::framework::framework_prompt_generator::FRAMEWORK_PROMPT_MAX_CHARS;
    let catalog =
        sb_providers::agents::providers::provider_model_catalog_store::resolve_provider_model_catalog_path(
            None,
        )
        .replace(&runtime_paths::safe_current_working_directory("/"), "<cwd>");
    // The product's own `os.tmpdir()`, through the one public path that takes it.
    let tests = Env::from([("VITEST".to_owned(), "1".to_owned())]);
    let tmp = sb_learning::agents::tool_failure_archive::tool_failure_archive_root(&tests)
        .strip_suffix("strada-tool-failures")
        .unwrap()
        .trim_end_matches(std::path::MAIN_SEPARATOR)
        .to_owned();
    Value::Object(Object::from_iter([
        ("values", Value::Object(Object::from_iter(values))),
        ("homedir", text(home)),
        ("tmpdir", Value::from(tmp.as_str())),
        ("zone", text(zone)),
        ("startupCa", Value::Array(ca.into_iter().collect())),
        (
            "child",
            Value::from(String::from_utf8_lossy(&child.stdout).as_ref()),
        ),
        (
            "positiveInt",
            Value::from(sb_retrieval::vault::env_helpers::parse_positive_int_env(
                "HNSW_M", 7.0,
            )),
        ),
        (
            "excludes",
            Value::Array(excludes.iter().map(|e| Value::from(e.as_str())).collect()),
        ),
        ("vaultBudget", Value::from(budget)),
        ("promptMax", Value::from(prompt_max)),
        ("proxy", Value::from(proxy)),
        ("catalog", Value::from(catalog.as_str())),
    ]))
}

fn dotenv_text(entries: &[(String, String)], fill: impl Fn(&str) -> String) -> String {
    entries
        .iter()
        .map(|(k, v)| format!("{k}=\"{}\"\n", fill(v)))
        .collect()
}

fn after_reload(keys: &[String], prepared: &Env) -> Value {
    let values = keys.iter().map(|key| {
        let read = runtime_paths::env_var(key);
        assert_eq!(
            prepared.get(key.as_str()),
            read.as_ref(),
            "{key} in the map"
        );
        let listed = runtime_paths::process_env();
        assert_eq!(listed.get(key.as_str()), read.as_ref(), "{key} for a copy");
        (key.as_str(), text(read))
    });
    let values = Value::Object(Object::from_iter(values));
    let child = shell()
        .args([
            "-c",
            r#"printf "%s|%s" "${OPENAI_MODEL-unset}" "${GROQ_API_KEY-unset}""#,
        ])
        .output()
        .unwrap();
    let child = String::from_utf8_lossy(&child.stdout).into_owned();
    Value::Object(Object::from_iter([
        ("values", values),
        ("child", Value::from(child.as_str())),
    ]))
}

/// The case's process: `.env` and the environment are the ones the parent laid out.
#[test]
fn child() {
    let Ok(out) = std::env::var(CHILD) else {
        return;
    };
    let cases = sb_replay::load_here(&fixture()).unwrap();
    let name = std::env::var("W10_ENV1_CASE").unwrap();
    let case = cases.iter().find(|c| c.name == name).unwrap();
    let root = runtime_paths::resolve_install_root(env!("CARGO_MANIFEST_DIR"));
    let (_, prepared) =
        sb_app::prepare_environment(runtime_paths::process_env(), &root, &["start".to_owned()])
            .unwrap();
    sb_app::environment::adopt(&prepared);
    let answered = if case.op == "reload" {
        let mut prepared = prepared;
        let path = std::env::var("STRADA_HOME").unwrap() + "/.env";
        std::fs::write(&path, dotenv_text(&entries(case, "next"), |v| v.to_owned())).unwrap();
        let removed = case.input.get("removed").and_then(Value::as_array).unwrap();
        let removed: Vec<String> = removed
            .iter()
            .map(|v| v.as_str().unwrap().to_string_lossy())
            .collect();
        sb_app::environment::reload(&mut prepared, &path, &removed).unwrap();
        after_reload(&keys(case), &prepared)
    } else {
        ask(&keys(case), &prepared)
    };
    std::fs::write(out, written(&answered)).unwrap();
}

#[test]
fn every_reader_sees_what_the_original_sees() {
    if std::env::var_os(CHILD).is_some() {
        return;
    }
    let mut cases = sb_replay::load_here(&fixture()).unwrap();
    cases.retain(|case| case.op != "process");
    assert_eq!(cases.len(), 11);
    let mut wrong = Vec::new();
    for case in &cases {
        let dir = TempDir::new().unwrap();
        let root = sb_log::node_fs::canonicalize(dir.path()).unwrap();
        // With `/`, which Windows takes too: in a `.env` a `\r` of a quoted value is a return.
        let ca = root.join("ca").to_string_lossy().replace('\\', "/");
        let fill = |value: &str| value.replace("<ca>", &ca);
        std::fs::write(
            root.join(".env"),
            dotenv_text(&entries(case, "dotenv"), fill),
        )
        .unwrap();
        let out = root.join("out.json");
        let run = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "child", "--nocapture", "--test-threads=1"])
            .env_clear()
            // Windows needs this one to load its libraries and open a socket.
            .envs(
                std::env::var_os("SystemRoot")
                    .filter(|_| cfg!(windows))
                    .map(|v| ("SystemRoot", v)),
            )
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("STRADA_HOME", &root)
            .env("STRADA_SOURCE_CHECKOUT", "false")
            .env(CHILD, &out)
            .env("W10_ENV1_CASE", &case.name)
            .envs(entries(case, "env").iter().map(|(k, v)| (k, fill(v))))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&run.stderr);
        assert!(run.status.success(), "{}: {said}", case.name);
        // As the answers' JSON writes the folder: a backslash is two.
        let quoted = written(&Value::from(ca.as_str()));
        let got = std::fs::read_to_string(&out)
            .unwrap()
            .replace(quoted.trim_matches('"'), "<ca>");
        // The `sh` of Git for Windows gives an empty TMPDIR as the case's folder and `/=`.
        let got = match msys(&root) {
            Some(folder) => got.replace(&format!("||{folder}/="), "||"),
            None => got,
        };
        let got = json::parse(&got).unwrap();
        let Outcome::Ok(expected) = &case.expect else {
            panic!("{}: not a value", case.name)
        };
        let expected = &on_windows(expected);
        if written(expected) != written(&got) {
            wrong.push(format!(
                "{}:\n original {}\n rust     {}",
                case.name,
                written(expected),
                written(&got)
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The folder as the `sh` of Git for Windows writes it: `C:\a` is `/c/a`.
fn msys(folder: &std::path::Path) -> Option<String> {
    let text = folder.to_str()?.replace('\\', "/");
    let (drive, below) = text.split_once(':').filter(|_| cfg!(windows))?;
    Some(format!("/{}{below}", drive.to_ascii_lowercase()))
}

/// What the original answers otherwise on Windows, where these were recorded on Linux:
/// `os.tmpdir()` with neither `TEMP` nor `TMP`, the separator of `path.join`, and
/// `os.homedir()`, which reads `USERPROFILE` and never `HOME`.
fn on_windows(expected: &Value) -> Value {
    let Some(root) = std::env::var("SystemRoot").ok().filter(|_| cfg!(windows)) else {
        return expected.clone();
    };
    let mut windows = expected.clone();
    if let Value::Object(answers) = &mut windows {
        if answers.get("tmpdir").is_some() {
            answers.insert("tmpdir", Value::from(format!(r"{root}\temp").as_str()));
        }
        let asked = answers.get("homedir").and_then(Value::as_str);
        let profile = std::env::var("USERPROFILE").ok();
        if let (true, Some(profile)) = (asked.is_some(), profile) {
            answers.insert("homedir", Value::from(profile.as_str()));
        }
        if let Some(catalog) = answers.get("catalog").and_then(Value::as_str) {
            let catalog = catalog.to_string_lossy().replace('/', r"\");
            answers.insert("catalog", Value::from(catalog.as_str()));
        }
    }
    windows
}
