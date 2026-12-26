//! `goals/decomposition-failure-archive.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_goals::goals::decomposition_failure_archive::{
    DECOMPOSITION_FAILURE_CAP, archive_decomposition_failure, decomposition_failure_root,
};
use sb_log::runtime_paths::Env;
use sb_replay::TempDir;

/// 2026-09-09T19:41:21.000Z.
const AT: f64 = 1_788_982_881_000.0;

fn env(name: &str, value: &str) -> Env {
    [(name.to_owned(), value.to_owned())].into_iter().collect()
}

#[test]
fn keeps_the_whole_reply_never_overwrites_and_stops_at_the_cap() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().to_string();
    let a = archive_decomposition_failure(
        &"<reasoning>x</reasoning>\n{not a plan}".into(),
        &root,
        Some(AT),
    )
    .unwrap();
    let b = archive_decomposition_failure(&"second".into(), &root, Some(AT)).unwrap();
    assert_ne!(a, b);
    assert!(
        std::fs::read_to_string(&a)
            .unwrap()
            .contains("{not a plan}")
    );
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2);
    for i in 0..DECOMPOSITION_FAILURE_CAP {
        std::fs::write(format!("{root}/pad-{i}.txt"), "x").unwrap();
    }
    assert_eq!(
        archive_decomposition_failure(&"over cap".into(), &root, Some(AT)),
        None
    );
}

#[test]
fn returns_undefined_instead_of_throwing_when_the_root_cannot_be_created() {
    let temp = TempDir::new().unwrap();
    let blocker = format!("{}/a-file", temp.path());
    std::fs::write(&blocker, "x").unwrap();
    assert_eq!(
        archive_decomposition_failure(&"x".into(), &format!("{blocker}/impossible"), None),
        None
    );
}

#[test]
fn lives_under_strada_home_strada_analysis_under_the_temp_root_while_vitest_runs_or_where_the_env_says()
 {
    assert_eq!(
        decomposition_failure_root(&env("STRADA_HOME", "/h")),
        "/h/.strada/analysis/decomposition-failures"
    );
    let tmp = std::env::temp_dir();
    assert_eq!(
        decomposition_failure_root(&env("VITEST", "true")),
        format!(
            "{}/strada-decomposition-failures",
            tmp.to_string_lossy().trim_end_matches('/')
        )
    );
    assert_eq!(
        decomposition_failure_root(&env("STRADA_DECOMPOSITION_FAILURE_DIR", "/x")),
        "/x"
    );
    assert!(!std::path::Path::new("/x").exists());
}

/// The test runs itself again in a process whose `HOME` is empty.
#[cfg(unix)]
#[test]
fn an_empty_home_is_the_home() {
    if std::env::var("SB_GOALS_PRINT_ROOT").is_ok() {
        println!("root={}", decomposition_failure_root(&Env::new()));
        return;
    }
    let run = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "an_empty_home_is_the_home", "--nocapture"])
        .envs([("HOME", ""), ("SB_GOALS_PRINT_ROOT", "1")])
        .output()
        .unwrap();
    let out = String::from_utf8(run.stdout).unwrap();
    // As the original answers with `HOME=""`.
    assert!(
        out.contains("root=.strada/analysis/decomposition-failures\n"),
        "{out}"
    );
}
