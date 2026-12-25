//! `src/security/path-guard-credential-stores.test.ts`. The two cases that scan a command
//! need `agents/tools/shell-sensitive-paths.ts`, which is not ported.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod paths_common;

use paths_common::*;
use sb_replay::TempDir;
use sb_security::security::path_guard::is_sensitive_path;

const STORES: [&str; 11] = [
    ".aws/credentials",
    ".aws/config",
    ".git-credentials",
    ".config/git/credentials",
    ".docker/config.json",
    ".kube/config",
    ".config/gh/hosts.yml",
    ".pgpass",
    ".codex/auth.json",
    ".local/share/opencode/auth.json",
    ".strada/locks/0123abcd.operator.json",
];

#[test]
fn refuses_each_standard_credential_store() {
    let home = TempDir::new().unwrap();
    for store in STORES {
        assert!(is_sensitive_path(&home.join(store)).unwrap(), "{store}");
        let windows = format!("C:\\Users\\o\\{}", store.replace('/', "\\"));
        assert!(is_sensitive_path(&windows).unwrap(), "{windows}");
    }
}

#[test]
fn leaves_ordinary_project_files_with_the_same_base_names_open() {
    let home = TempDir::new().unwrap();
    let project = home.join("proj");
    mkdirs(&format!("{project}/Assets"));
    for name in [
        "Assets/config.json",
        "Assets/auth.json",
        "Assets/hosts.yml",
        "Assets/Docker/config.json",
        "Assets/Kube/config",
        "ProjectSettings/credentials.txt",
        "Packages/manifest.json",
        "Assets/Locks/x.operator.json",
    ] {
        assert!(
            !is_sensitive_path(&format!("{project}/{name}")).unwrap(),
            "{name}"
        );
    }
}
