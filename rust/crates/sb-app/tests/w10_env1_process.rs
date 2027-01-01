//! What a child is left of the process that started it, as Node leaves it: the case
//! `what a child is left` of `rust/fixtures/sb-app/W10-ENV1/env.json`.
#![allow(clippy::unwrap_used)]

#[cfg(unix)]
use std::path::Path;
#[cfg(unix)]
use std::process::Command;

#[cfg(unix)]
use sb_replay::Outcome;

// Descriptors and `ulimit` are a Unix process's own.
#[cfg(unix)]
const CHILD: &str = "W10_ENV1_PROCESS";

/// The process under test: it was given descriptor 5 and a low limit.
#[cfg(unix)]
#[test]
fn child() {
    let Ok(asked) = std::env::var(CHILD) else {
        return;
    };
    sb_app::environment::start_as_node();
    let output = Command::new("sh").args(["-c", &asked]).output().unwrap();
    std::fs::write(
        std::env::var("W10_ENV1_PROCESS_OUT").unwrap(),
        output.stdout,
    )
    .unwrap();
}

#[cfg(unix)]
#[test]
fn a_child_is_left_what_node_leaves_it() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-app/W10-ENV1/env.json");
    let cases = sb_replay::load_here(&fixture).unwrap();
    let case = cases.iter().find(|c| c.op == "process").unwrap();
    let Outcome::Ok(expected) = &case.expect else {
        panic!("not a value")
    };
    let expected = expected.as_str().unwrap().to_string_lossy();
    let dir = sb_replay::TempDir::new().unwrap();
    let out = Path::new(&dir.path()).join("out");
    let asked = r#"(: <&5) 2>/dev/null && printf "fd open, " || printf "fd closed, "; [ "$(ulimit -n)" -gt 100 ] && printf raised || printf same"#;
    let status = Command::new("sh")
        .args([
            "-c",
            r#"ulimit -S -n 100; exec 5</dev/null; exec "$0" --exact child --test-threads=1"#,
        ])
        .arg(std::env::current_exe().unwrap())
        .env(CHILD, asked)
        .env("W10_ENV1_PROCESS_OUT", &out)
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(std::fs::read_to_string(out).unwrap(), expected);
}
