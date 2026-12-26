//! The two cases of `src/security/path-guard-credential-stores.test.ts` that judge a shell
//! command; the others are in `sb-security`.

#![allow(clippy::unwrap_used)]

mod w6t2_shell_support;

use sb_tools::agents::tools::shell_exec::{SensitiveScanOptions, sensitive_command_paths};
use w6t2_shell_support::World;

/// `$B/home` is the home directory, with the project inside it.
fn home() -> (World, String, String) {
    let world = World::new();
    let home = world.here("$B/home");
    let project = format!("{home}/proj");
    std::fs::create_dir_all(format!("{project}/Assets")).unwrap();
    (world, home, project)
}

fn refuses(command: &str, home: &str, project: &str, budget: Option<f64>) {
    let options = SensitiveScanOptions {
        env: vec![("HOME".to_owned(), home.to_owned())],
        glob_entry_budget: budget,
        ..SensitiveScanOptions::default()
    };
    let hits = sensitive_command_paths(command, project, &options).unwrap();
    assert!(!hits.is_empty(), "{command} (budget {budget:?})");
}

#[test]
fn refuses_a_command_that_names_one_however_the_home_directory_is_written() {
    let (_world, home, project) = home();
    for command in [
        "cat ~/.aws/credentials",
        "cat $HOME/.docker/config.json",
        &format!("cat {home}/.kube/config"),
        "cat ~/.codex/auth.json",
        "cat ~/.strada/locks/0123abcd.operator.json",
    ] {
        refuses(command, &home, &project, None);
    }
}

#[test]
fn refuses_a_glob_into_one_whether_expanded_against_the_disk_or_judged_conservatively() {
    let (world, home, project) = home();
    for store in [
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
    ] {
        world.write(&format!("../home/{store}"), "secret\n");
    }
    for command in [
        "cat ~/.aws/cred*",
        "cat ~/.git-cred*",
        "cat ~/.docker/conf*",
        "cat ~/.kube/c*",
        "cat ~/.config/gh/h*",
        "cat ~/.pg*",
        "cat ~/.codex/a*",
        "cat ~/.local/share/opencode/a*",
        "cat ~/.strada/locks/*.json",
    ] {
        refuses(command, &home, &project, None);
        // Over budget, the glob is judged by the names a protected file can take.
        refuses(command, &home, &project, Some(0.0));
    }
}
