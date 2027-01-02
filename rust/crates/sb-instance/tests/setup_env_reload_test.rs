//! The cases of `core/setup-env-reload.test.ts` that ask for the daemon mode.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::fs;

use sb_config::core::setup_env_reload::{ReloadEnvOptions, reload_env_after_setup};
use sb_config::dotenv::EncryptedVault;
use sb_instance::core::daemon_mode::should_enable_daemon_mode;
use sb_log::runtime_paths::Env;
use sb_replay::TempDir;

fn enabled(daemon_flag: bool, env: &Env) -> bool {
    should_enable_daemon_mode("web", daemon_flag, &|name| env.get(name).cloned())
}

fn env(pairs: &[(&str, &str)]) -> Env {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn env_file(dir: &TempDir, content: &str) -> String {
    let path = dir.join(".env");
    fs::write(&path, content).unwrap();
    path
}

fn reload(path: &str, env: &mut Env, removed: &[&str]) -> Result<(), EncryptedVault> {
    let removed: Vec<String> = removed.iter().map(|k| (*k).to_owned()).collect();
    reload_env_after_setup(ReloadEnvOptions {
        path,
        env,
        process_env: Some(&Env::new()),
        removed_keys: &removed,
        home_dir: "/nowhere",
    })
}

#[test]
fn flips_should_enable_daemon_mode_back_on_when_the_new_env_omits_the_key() {
    let dir = TempDir::new().unwrap();
    let mut found = env(&[("STRADA_DAEMON_ENABLED", "false"), ("UNRELATED", "keep")]);
    let path = env_file(&dir, "UNITY_PROJECT_PATH=/tmp/x\n");
    assert!(!enabled(false, &found));
    reload(&path, &mut found, &[]).unwrap();
    assert!(enabled(false, &found));
    assert_eq!(found.get("UNRELATED").unwrap(), "keep");
    assert_eq!(found.get("UNITY_PROJECT_PATH").unwrap(), "/tmp/x");
}

#[test]
fn applies_an_explicit_true_written_by_the_wizard_over_a_stale_false() {
    let dir = TempDir::new().unwrap();
    let mut found = env(&[("STRADA_DAEMON_ENABLED", "false")]);
    let path = env_file(&dir, "STRADA_DAEMON_ENABLED=true\n");
    reload(&path, &mut found, &[]).unwrap();
    assert!(enabled(false, &found));
}

#[test]
fn keeps_an_explicit_opt_out_written_by_the_wizard() {
    let dir = TempDir::new().unwrap();
    let mut found = env(&[("STRADA_DAEMON_ENABLED", "true")]);
    let path = env_file(&dir, "STRADA_DAEMON_ENABLED=false\n");
    reload(&path, &mut found, &[]).unwrap();
    assert!(!enabled(false, &found));
    assert!(enabled(true, &found));
}
