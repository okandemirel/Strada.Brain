//! `rust/fixtures/sb-app/W10-ENV1/env.json`: what each reader of the original sees of a key that
//! is set in the process environment, in `.env`, in both, or empty. Each case is a process of its
//! own, started with the case's environment, which prepares and adopts the environment as the
//! program does and then asks the Rust readers.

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
            assert_eq!(std::env::var(key).ok(), read, "{key} in the environment");
            (key.as_str(), text(read))
        })
        .collect();
    let env = |name: &str| runtime_paths::env_var(name);
    let home = runtime_paths::env_var("HOME").map(|_| runtime_paths::home_dir());
    let zone = runtime_paths::env_var("TZ")
        .filter(|tz| !tz.is_empty())
        .and_then(|_| sb_js::date::system_zone().0.map(str::to_owned));
    let ca = runtime_paths::startup_env_var_os("NODE_EXTRA_CA_CERTS")
        .filter(|path| !path.is_empty())
        .map(|path| {
            let path = path.to_string_lossy().into_owned();
            Value::from(if path.ends_with("p.pem") { "p" } else { "d" })
        });
    let child = Command::new("sh")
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
    let tmp = ["TMPDIR", "TMP", "TEMP"]
        .iter()
        .filter_map(|name| runtime_paths::env_var(name))
        .find(|value| !value.is_empty())
        .unwrap_or_else(|| "/tmp".to_owned());
    let tmp = match tmp.strip_suffix('/') {
        Some(cut) if !cut.is_empty() => cut.to_owned(),
        _ => tmp,
    };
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

/// The case's process: `.env` and the environment are the ones the parent laid out.
#[test]
#[allow(unsafe_code)]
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
    // SAFETY: the other test of this binary does nothing in this process, and the harness waits.
    unsafe { sb_app::environment::adopt(&prepared) };
    std::fs::write(out, written(&ask(&keys(case), &prepared))).unwrap();
}

#[test]
fn every_reader_sees_what_the_original_sees() {
    if std::env::var_os(CHILD).is_some() {
        return;
    }
    let mut cases = sb_replay::load_here(&fixture()).unwrap();
    cases.retain(|case| case.op == "readers");
    assert_eq!(cases.len(), 8);
    let mut wrong = Vec::new();
    for case in &cases {
        let dir = TempDir::new().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let ca = root.join("ca").to_string_lossy().into_owned();
        let fill = |value: &str| value.replace("<ca>", &ca);
        let dotenv: String = entries(case, "dotenv")
            .iter()
            .map(|(k, v)| format!("{k}=\"{}\"\n", fill(v)))
            .collect();
        std::fs::write(root.join(".env"), dotenv).unwrap();
        let out = root.join("out.json");
        let run = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "child", "--nocapture", "--test-threads=1"])
            .env_clear()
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
        let got = std::fs::read_to_string(&out).unwrap().replace(&ca, "<ca>");
        let got = json::parse(&got).unwrap();
        let Outcome::Ok(expected) = &case.expect else {
            panic!("{}: not a value", case.name)
        };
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
