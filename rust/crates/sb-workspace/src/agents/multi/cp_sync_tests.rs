//! A socket and a FIFO, on their own and inside a folder, against what the original's `cpSync`
//! (with a filter, as the lease sync calls it) did with them.

#![allow(clippy::unwrap_used)]

use std::fs;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::Command;

use sb_js::json::Value;
use sb_replay::{Outcome, TempDir, assert_replay, object};

use super::cp_sync;

/// Every name below `dir`.
fn listed(dir: &str, below: &str, found: &mut Vec<String>) {
    for entry in fs::read_dir(format!("{dir}/{below}")).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        let name = format!("{below}{name}");
        found.push(name.clone());
        if Path::new(&format!("{dir}/{name}")).is_dir() {
            listed(dir, &format!("{name}/"), found);
        }
    }
}

#[test]
fn a_socket_and_a_fifo_are_refused_as_by_the_original() {
    let fixture = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-goals/W12-DATA1/special-files.json"
    ));
    assert_replay(fixture, |case| {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path();
        let (src, dest) = (format!("{dir}/src"), format!("{dir}/dest"));
        fs::create_dir(&src).unwrap();
        let special = format!("{src}/special");
        // A socket's name stays when its listener is gone.
        if case.input.get("kind") == Some(&Value::from("fifo")) {
            assert!(
                Command::new("mkfifo")
                    .arg(&special)
                    .status()
                    .unwrap()
                    .success()
            );
        } else {
            // Bound under a short name and moved: a socket's path may not be long (104 bytes
            // on macOS), and temporary folders there are.
            let short = std::env::temp_dir().join(format!("sk{}", std::process::id()));
            drop(UnixListener::bind(&short).unwrap());
            fs::rename(&short, &special).unwrap();
        }
        let whole = case.input.get("whole") == Some(&Value::Bool(true));
        let from = if whole { &src } else { &special };
        Outcome::ok(match cp_sync(from, &dest, &|_| Ok(true)) {
            Ok(()) => {
                let mut found = Vec::new();
                listed(&dir, "", &mut found);
                found.sort();
                let found = found.into_iter().map(Value::from).collect();
                object([("copied", Value::Array(found))])
            }
            Err(crate::error::Error::Fs(error)) => {
                let message = error.message.replace(&dir, "$DIR");
                object([
                    ("code", error.code.as_str().into()),
                    ("message", message.into()),
                ])
            }
            Err(other) => other.to_string().into(),
        })
    });
}
