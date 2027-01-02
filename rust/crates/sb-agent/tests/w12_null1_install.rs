//! `fixtures/sb-agent/W12-NULL1/install.ts`: whole turns that install Strada.Core and
//! Strada.Modules, with a `git` of the test's own.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::unimplemented)]

mod common;
mod memory;
mod turns;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use sb_js::json::Value;
use sb_replay::{Outcome, TempDir};
use turns::{turns, without_marks};

const GIT: &str = r##"#!/bin/sh
PATH=/usr/bin:/bin
printf '%s\n' "$*" >> "$(dirname "$0")/asked"
case "$1" in
rev-parse) pwd ;;
submodule)
  if [ -e "fail-${4##*.}" ]; then echo "fatal: unable to add $4" >&2; exit 128; fi
  mkdir -p "$4" && echo '{}' > "$4/package.json" ;;
esac
"##;

#[test]
fn the_recorded_installs_replay_equal() {
    let logs = TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/install.log", logs.path())).unwrap();
    let bin = TempDir::new().unwrap();
    let git = format!("{}/git", bin.path());
    std::fs::write(&git, GIT).unwrap();
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
    let asked = format!("{}/asked", bin.path());

    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-agent/W12-NULL1/install.json");
    let cases = sb_replay::load(&fixture).unwrap();
    assert_eq!(cases.len(), 5);
    for case in &cases {
        let _ = std::fs::remove_file(&asked);
        let mut input = case.input.as_object().unwrap().clone();
        input.insert("path", Value::from(bin.path().as_str()));
        let turn = sb_rt::run(async move { turns(Value::Object(input)).await }).unwrap();
        let git: Vec<Value> = std::fs::read_to_string(&asked)
            .unwrap_or_default()
            .lines()
            .map(Value::from)
            .collect();
        let Outcome::Ok(wanted) = &case.expect else {
            panic!("{}: the original threw", case.name);
        };
        let git = Value::Array(git);
        assert_eq!(Some(&git), wanted.get("git"), "{}", case.name);
        let wanted = without_marks(wanted.get("turn").unwrap().clone());
        let text = |v: &Value| sb_js::json::stringify(v).unwrap().replace("],", "],\n");
        let (got, wanted) = (text(&turn), text(&wanted));
        for (got, wanted) in got.lines().zip(wanted.lines()) {
            assert_eq!(got, wanted, "{}", case.name);
        }
        assert_eq!(got, wanted, "{}", case.name);
    }
}
