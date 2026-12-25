//! `core/setup-env-reload.test.ts`, and the refusal of an encrypted `.env.vault`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::fs;

use sb_config::core::setup_env_reload::{ReloadEnvOptions, reload_env_after_setup};
use sb_config::dotenv::EncryptedVault;
use sb_log::runtime_paths::Env;
use sb_replay::TempDir;

/// `shouldEnableDaemonMode` of `core/daemon-mode.ts`, which another unit ports.
fn should_enable_daemon_mode(daemon_flag: bool, env: &Env) -> bool {
    daemon_flag
        || env
            .get("STRADA_DAEMON_ENABLED")
            .is_none_or(|v| v != "false")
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
    assert!(!should_enable_daemon_mode(false, &found));
    reload(&path, &mut found, &[]).unwrap();
    assert!(should_enable_daemon_mode(false, &found));
    assert_eq!(found.get("UNRELATED").unwrap(), "keep");
    assert_eq!(found.get("UNITY_PROJECT_PATH").unwrap(), "/tmp/x");
}

#[test]
fn drops_the_keys_the_save_removed_from_the_file() {
    let dir = TempDir::new().unwrap();
    let mut found = env(&[("OPENAI_API_KEY", "sk-removed"), ("KEEP", "yes")]);
    let path = env_file(&dir, "KIMI_API_KEY=sk-kimi\n");
    reload(&path, &mut found, &["OPENAI_API_KEY"]).unwrap();
    assert_eq!(found.get("OPENAI_API_KEY"), None);
    assert_eq!(found.get("KIMI_API_KEY").unwrap(), "sk-kimi");
    assert_eq!(found.get("KEEP").unwrap(), "yes");
}

#[test]
fn applies_an_explicit_true_written_by_the_wizard_over_a_stale_false() {
    let dir = TempDir::new().unwrap();
    let mut found = env(&[("STRADA_DAEMON_ENABLED", "false")]);
    let path = env_file(&dir, "STRADA_DAEMON_ENABLED=true\n");
    reload(&path, &mut found, &[]).unwrap();
    assert!(should_enable_daemon_mode(false, &found));
}

#[test]
fn keeps_an_explicit_opt_out_written_by_the_wizard() {
    let dir = TempDir::new().unwrap();
    let mut found = env(&[("STRADA_DAEMON_ENABLED", "true")]);
    let path = env_file(&dir, "STRADA_DAEMON_ENABLED=false\n");
    reload(&path, &mut found, &[]).unwrap();
    assert!(!should_enable_daemon_mode(false, &found));
    assert!(should_enable_daemon_mode(true, &found));
}

#[test]
fn a_key_and_an_encrypted_vault_stop_the_reload_and_change_nothing_from_the_file() {
    let dir = TempDir::new().unwrap();
    let path = env_file(&dir, "KIMI_API_KEY=from-the-plain-file\n");
    fs::write(format!("{path}.vault"), "DOTENV_VAULT_CI=\"x\"\n").unwrap();
    let mut found = env(&[("DOTENV_KEY", "dotenv://:key_00@example.invalid/x")]);
    // The process' own environment: `process_env` is `None`.
    let refused = reload_env_after_setup(ReloadEnvOptions {
        path: &path,
        env: &mut found,
        process_env: None,
        removed_keys: &[],
        home_dir: "/nowhere",
    })
    .unwrap_err();
    assert_eq!(
        refused.to_string(),
        format!(
            "DOTENV_KEY is set and {path}.vault exists: the encrypted .env.vault is not \
             supported. Unset DOTENV_KEY or remove that file."
        )
    );
    assert_eq!(found.get("KIMI_API_KEY"), None);
}
