//! The web portal in a headless Chromium: the `strada` program is driven through the same journey
//! as the original daemon (rust/fixtures/sb-web/W12-PORT1/drive.mjs), and every step must show
//! the same page, toasts, console errors, requests and socket frames. The original's side is recorded
//! (`portal.json`, by record.ts); `SB_PORTAL_ORIGINAL=<file>` names one taken on this machine
//! instead.
//!
//!   npm ci && npm --prefix web-portal ci && npm --prefix web-portal run build
//!   cargo test -p sb-app --test portal_browser -- --ignored
#![cfg(unix)]

use std::path::PathBuf;
use std::process::Command;

use sb_js::json::{self, Value};

fn read(path: &std::path::Path) -> Value {
    let text = sb_replay::read_to_string(path).expect("a recording");
    json::parse(&text).expect("JSON")
}

fn lines(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .expect("a list")
        .iter()
        .map(|line| line.as_str().expect("a line").to_string_lossy())
        .collect()
}

/// The lines only one side has, each as often as it is missing from the other.
fn only(these: &[String], those: &[String]) -> Vec<String> {
    let mut left = those.to_vec();
    these
        .iter()
        .filter(|line| match left.iter().position(|other| other == *line) {
            Some(at) => {
                left.swap_remove(at);
                false
            }
            None => true,
        })
        .cloned()
        .collect()
}

#[test]
#[ignore = "needs the built portal (web-portal/dist), node_modules and a Chromium"]
fn the_portal_shows_of_the_port_what_it_shows_of_the_original() {
    let fixtures =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-web/W12-PORT1");
    let original = std::env::var_os("SB_PORTAL_ORIGINAL")
        .map_or_else(|| fixtures.join("portal.json"), PathBuf::from);
    // `SB_PORTAL_OUT` keeps the port's side for a person to read.
    let kept = std::env::var_os("SB_PORTAL_OUT").map(PathBuf::from);
    let out = kept.clone().unwrap_or_else(|| {
        std::env::temp_dir().join(format!("sb-portal-port-{}.json", std::process::id()))
    });
    let status = Command::new("node")
        .arg(fixtures.join("drive.mjs"))
        .arg("port")
        .arg(&out)
        .env("SB_PORT_BINARY", env!("CARGO_BIN_EXE_strada"))
        .status()
        .expect("node on PATH");
    assert!(status.success(), "the drive of the port failed: {status}");

    let (want, got) = (read(&original), read(&out));
    if kept.is_none() {
        let _ = std::fs::remove_file(&out);
    }
    let steps = |of: &Value| {
        of.get("steps")
            .and_then(Value::as_array)
            .expect("steps")
            .to_vec()
    };
    let (want_steps, got_steps) = (steps(&want), steps(&got));
    let mut differences = String::new();
    for (want, got) in want_steps.iter().zip(&got_steps) {
        let name = want.get("name").and_then(Value::as_str);
        assert_eq!(name, got.get("name").and_then(Value::as_str), "the steps");
        for key in ["shows", "toasts", "console", "requests", "sent", "received"] {
            let (a, b) = (lines(want.get(key)), lines(got.get(key)));
            if a != b {
                differences.push_str(&format!(
                    "\n## {} · {key}\noriginal only: {:?}\nport only: {:?}",
                    name.expect("a name").to_string_lossy(),
                    only(&a, &b),
                    only(&b, &a),
                ));
            }
        }
    }
    assert_eq!(want_steps.len(), got_steps.len(), "the number of steps");
    assert_eq!(
        lines(want.get("asked")),
        lines(got.get("asked")),
        "what the model was asked for what a person sent"
    );
    assert!(differences.is_empty(), "{differences}");
}
