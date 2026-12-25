//! The loader's stop on an encrypted `.env.vault`. The loader reads this process' own
//! environment, once, so the test runs itself again with one of its own.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::process::Command;

use sb_config::config::config::{load_config, load_config_safe};
use sb_replay::TempDir;

const CHILD: &str = "W2_CFG2_VAULT_CHILD";

#[test]
fn startup_stops_when_dotenv_key_is_set_and_an_env_vault_exists() {
    if std::env::var_os(CHILD).is_some() {
        let error = load_config(None).unwrap_err().to_string();
        assert!(error.starts_with("DOTENV_KEY is set and "), "{error}");
        assert!(error.contains(".env.vault exists"), "{error}");
        assert_eq!(load_config_safe().unwrap_err(), error);
        return;
    }
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.join(".env"), "ANTHROPIC_API_KEY=invented\n").unwrap();
    std::fs::write(dir.join(".env.vault"), "DOTENV_VAULT=\"x\"\n").unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "startup_stops_when_dotenv_key_is_set_and_an_env_vault_exists",
        ])
        .current_dir(dir.path())
        .env(CHILD, "1")
        .env(
            "DOTENV_KEY",
            "dotenv://:key_invented@dotenvx.com/vault/.env.vault",
        )
        .env("STRADA_INSTALL_ROOT", dir.path())
        .env("STRADA_SOURCE_CHECKOUT", "true")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{said}");
    assert!(said.contains("1 passed"), "{said}");
}
