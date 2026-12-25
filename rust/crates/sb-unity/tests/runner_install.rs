//! `local-model-runner.test.ts`: installing, and the environment a model subprocess gets.

#![allow(clippy::unwrap_used)]

mod local_common;

use local_common::*;
use sb_unity::assets_local::local_model_runner::{LocalModelRunner, model_subprocess_env};

#[test]
fn reports_not_installed_for_a_model_id_with_no_marker() {
    let _world = World::new();
    assert!(!ok_runner().is_model_installed("definitely-not-a-model"));
}

#[test]
fn installs_a_pip_model_by_creating_the_venv_and_running_pip() {
    let world = World::new();
    let (spawn, calls) = spawn_ok();
    let runner = LocalModelRunner::new(spawn);
    let result = run(async move { runner.install(spec("sd15"), None).await });
    assert!(result.ok);
    let calls = calls.borrow();
    assert!(calls.iter().any(|c| c.has("install") && c.has("torch")));
    assert!(calls.iter().any(|c| c.has("venv")));
    assert!(exists(&world.marker("sd15")));
    assert!(names(&world.home.0).is_empty());
}

#[test]
fn writes_markers_under_the_install_root_never_under_home() {
    let world = World::new();
    let runner = ok_runner();
    run(async move { runner.install(spec("sd15"), None).await });
    assert!(exists(&world.marker("sd15")));
    assert!(exists(&world.path("scripts")));
    assert!(!exists(&world.home.path(".strada")));
    assert!(names(&world.home.0).is_empty());
}

#[test]
fn a_repo_install_that_fails_is_a_failed_install() {
    let world = World::new();
    let runner = ok_runner();
    let result = run(async move { runner.install(spec("triposr"), None).await });
    assert!(!result.ok);
    assert!(!exists(&world.marker("triposr")));
}

#[test]
fn surfaces_pip_failures_instead_of_marking_the_model_installed() {
    let world = World::new();
    world.venv();
    let runner = LocalModelRunner::new(spawn_fail(1, "resolution impossible"));
    assert!(runner.venv_ready());
    assert!(!exists(&world.marker("sd15")));
    let result = run(async move { runner.install(spec("sd15"), None).await });
    assert!(!result.ok);
    assert!(result.detail.to_string_lossy().contains("pip"));
    assert!(!exists(&world.marker("sd15")));
}

#[test]
fn a_failed_venv_creation_is_an_honest_failure_too() {
    let world = World::new();
    let runner = LocalModelRunner::new(spawn_fail(1, "no python3"));
    let result = run(async move { runner.install(spec("sd15"), None).await });
    assert!(!result.ok);
    assert!(result.detail.to_string_lossy().contains("venv"));
    assert!(!exists(&world.marker("sd15")));
}

#[test]
fn refuses_inference_for_a_model_that_is_not_installed() {
    let world = World::new();
    let runner = ok_runner();
    let (image, out) = (world.path("in.png"), world.path("out.obj"));
    let result =
        run(async move { runner.image_to_mesh(spec("triposr"), image, out).await }).unwrap();
    assert!(!result.ok);
    assert!(result.detail.to_string_lossy().contains("not installed"));
}

#[test]
fn no_model_subprocess_sees_this_processs_secrets() {
    let world = World::new();
    let secrets = [
        "ANTHROPIC_API_KEY",
        "OPENAI_API_KEY",
        "TELEGRAM_BOT_TOKEN",
        "DISCORD_BOT_TOKEN",
        "GITHUB_TOKEN",
        "SHELL_EXEC_ENV_PASSTHROUGH",
    ];
    environment(
        world.root(),
        &world.home.0,
        &[
            ("ANTHROPIC_API_KEY", "planted-value-1"),
            ("OPENAI_API_KEY", "planted-value-2"),
            ("TELEGRAM_BOT_TOKEN", "planted-value-3"),
            ("DISCORD_BOT_TOKEN", "planted-value-4"),
            ("GITHUB_TOKEN", "planted-value-5"),
            // The shell tool's operator passthrough is for builds, not for model code.
            ("SHELL_EXEC_ENV_PASSTHROUGH", "GITHUB_TOKEN"),
            ("HF_TOKEN", "needed-for-gated-weights"),
            ("PIP_INDEX_URL", "https://pypi.example/simple"),
        ],
    );
    let commit = spec("triposr").repo_commit.unwrap();
    let (spawn, calls) = recording(move |cmd, args| {
        if cmd == "git" && args[0] == "init" {
            // What the pinned checkout leaves behind, so the install carries on to pip.
            let repo = args.last().unwrap();
            std::fs::create_dir_all(join(repo, "tsr")).unwrap();
            put(&join(repo, "requirements.txt"), b"numpy\n");
        }
        if cmd == "git" && args.iter().any(|a| a == "rev-parse") {
            return said(0, &commit, "");
        }
        said(0, "ok", "")
    });
    let runner = LocalModelRunner::new(spawn);
    run(async move {
        runner.install(spec("sd15"), None).await;
        // The repo path: the pinned source, then pip.
        runner.install(spec("triposr"), None).await;
    });
    let calls = calls.borrow();
    assert!(calls.iter().any(|c| c.cmd == "git" && c.has("fetch")));
    assert!(calls.iter().any(|c| c.has("venv")));
    assert!(calls.iter().any(|c| c.has("-r")));
    let weights = world.path("weights");
    let path = std::env::var("PATH").ok();
    for call in calls.iter() {
        let what = format!(
            "{} {:?}",
            call.cmd,
            call.args.iter().take(3).collect::<Vec<_>>()
        );
        assert!(call.env.is_some(), "{what}");
        for secret in secrets {
            assert_eq!(call.var(secret), None, "{what}: {secret}");
        }
        assert_eq!(call.var("HOME"), Some(world.home.0.as_str()), "{what}");
        assert_eq!(call.var("HF_HOME"), Some(weights.as_str()), "{what}");
        assert_eq!(
            call.var("HF_TOKEN"),
            Some("needed-for-gated-weights"),
            "{what}"
        );
        assert_eq!(
            call.var("PIP_INDEX_URL"),
            Some("https://pypi.example/simple"),
            "{what}"
        );
        if let Some(path) = &path {
            assert_eq!(call.var("PATH"), Some(path.as_str()), "{what}");
        }
    }
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn get<'a>(env: &'a [(String, String)], key: &str) -> Option<&'a str> {
    env.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

#[test]
fn keeps_the_basics_and_withholds_everything_secret_looking() {
    let source = pairs(&[
        ("PATH", "/usr/bin"),
        ("HOME", "/home/u"),
        ("TMPDIR", "/tmp"),
        ("LANG", "C.UTF-8"),
        ("HTTPS_PROXY", "http://proxy:3128"),
        ("SSL_CERT_FILE", "/etc/ca.pem"),
        ("PYTORCH_ENABLE_MPS_FALLBACK", "1"),
        ("OPENAI_API_KEY", "planted-value-1"),
        ("SLACK_BOT_TOKEN", "planted-value-2"),
        ("NODE_OPTIONS", "--require /tmp/x.js"),
    ]);
    let env = model_subprocess_env(&source, &[("HF_HOME", "/w")], "linux");
    for (key, value) in &source[..7] {
        assert_eq!(get(&env, key), Some(value.as_str()), "{key}");
    }
    assert_eq!(get(&env, "HF_HOME"), Some("/w"));
    for key in ["OPENAI_API_KEY", "SLACK_BOT_TOKEN", "NODE_OPTIONS"] {
        assert_eq!(get(&env, key), None, "{key}");
    }
}

#[test]
fn matches_the_windows_basics_the_way_windows_spells_them() {
    let source = pairs(&[
        ("Path", "C:\\Windows"),
        ("SYSTEMROOT", "C:\\Windows"),
        ("ComSpec", "cmd.exe"),
        ("USERPROFILE", "C:\\Users\\u"),
        ("TEMP", "C:\\t"),
        ("OPENAI_API_KEY", "planted-value-1"),
    ]);
    let env = model_subprocess_env(&source, &[], "win32");
    for (key, value) in &source[..5] {
        assert_eq!(get(&env, key), Some(value.as_str()), "{key}");
    }
    assert_eq!(get(&env, "OPENAI_API_KEY"), None);
}

#[test]
fn an_override_named_like_an_index_stands_first() {
    let source = pairs(&[("PATH", "/usr/bin"), ("HF_TOKEN", "planted-value-1")]);
    let env = model_subprocess_env(&source, &[("HF_HOME", "/w"), ("0", "z")], "linux");
    assert_eq!(env.first(), Some(&("0".to_owned(), "z".to_owned())));
    assert_eq!(env.last(), Some(&("HF_HOME".to_owned(), "/w".to_owned())));
}
