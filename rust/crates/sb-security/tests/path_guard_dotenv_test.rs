//! `src/security/path-guard.dotenv.test.ts`.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use sb_security::security::path_guard::is_sensitive_path;

#[test]
fn blocks_every_real_dotenv_name() {
    for p in [
        ".env",
        ".env.local",
        ".env.production.local",
        ".env.bak.191546",
        "config/.env",
        "prod.env",
        "secrets.env",
        "staging.env",
        "config/local.env",
    ] {
        assert!(is_sensitive_path(p).unwrap(), "{p}");
    }
}

#[test]
fn allows_project_files_that_merely_contain_env() {
    for p in [
        "Game.Env.Settings.cs",
        "Forest.Env.prefab.meta",
        "Assets/Modules/Env/EnvController.cs",
        ".envrc",
        "skybox.environment",
    ] {
        assert!(!is_sensitive_path(p).unwrap(), "{p}");
    }
}
