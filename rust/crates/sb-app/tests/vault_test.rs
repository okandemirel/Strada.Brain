//! Startup stops on an encrypted `.env.vault` instead of reading the `.env` beside it.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use sb_app::PrepareError;
use sb_log::runtime_paths::Env;
use sb_replay::TempDir;

#[test]
fn prepare_refuses_an_encrypted_env_vault() {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.join(".env"), "A=1\n").unwrap();
    std::fs::write(dir.join(".env.vault"), "DOTENV_VAULT=\"x\"\n").unwrap();
    let env = Env::from([
        ("DOTENV_KEY".to_owned(), "invented".to_owned()),
        ("STRADA_SOURCE_CHECKOUT".to_owned(), "true".to_owned()),
        ("STRADA_INSTALL_ROOT".to_owned(), dir.path()),
    ]);
    let error = sb_app::prepare_environment(env, &dir.path(), &[]).unwrap_err();
    assert!(matches!(error, PrepareError::EncryptedVault(_)), "{error}");
}
