//! What Node says of this Windows machine, asked of the `node` on it.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]
#![cfg(windows)]

use std::process::Command;

use sb_log::node_process::{host_name, windows_tmpdir};

fn node(script: &str, env: &[(&str, Option<&str>)]) -> String {
    let mut command = Command::new("node");
    command.args(["-e", &format!("process.stdout.write(String({script}))")]);
    for (name, value) in env {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
    let said = command.output().unwrap();
    assert!(said.status.success(), "{script}");
    String::from_utf8(said.stdout).unwrap()
}

/// Locks shared with the original name the machine: another spelling is another machine.
#[test]
fn the_name_of_the_machine() {
    assert_eq!(host_name(), node("require('os').hostname()", &[]));
}

#[test]
fn the_temporary_folder() {
    let system = std::env::var("SystemRoot").unwrap();
    for (temp, tmp) in [
        (Some("C:\\t\\"), Some("D:\\u")),
        (Some("C:\\"), None),
        (Some("\\"), None),
        (Some("C:\\t\\\\"), None),
        (Some("C:/t/"), None),
        (None, Some("rel\\")),
        (None, None),
    ] {
        let ours = windows_tmpdir(|name| match name {
            "TEMP" => temp.map(str::to_owned),
            "TMP" => tmp.map(str::to_owned),
            "SystemRoot" => Some(system.clone()),
            _ => None,
        });
        let theirs = node("require('os').tmpdir()", &[("TEMP", temp), ("TMP", tmp)]);
        assert_eq!(ours, theirs, "{temp:?} {tmp:?}");
    }
}
