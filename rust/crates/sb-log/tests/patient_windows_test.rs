//! The Windows twin of `patient_test.rs`: a Node child that was given this process's piped
//! stdout and was then killed leaves nothing behind that loses output.
#![cfg(windows)]
#![allow(clippy::unwrap_used)]

use std::io::{BufRead, BufReader, Read};
use std::process::{Command, Stdio};
use std::time::Duration;

use sb_log::patient::console_log;

const CHILD: &str = "SB_PATIENT_CHILD";
const TEST: &str = "every_line_arrives_after_a_node_child_held_the_pipe";

fn line(n: u32) -> String {
    format!("line {n} {}", "x".repeat(1_000))
}

/// The writer, in a process of its own whose stdout is the pipe.
fn write_after_node() {
    let mut node = Command::new("node")
        .args([
            "-e",
            "process.stdout.write('from node\\n'); process.stderr.write('ready\\n'); \
             setInterval(() => {}, 1000)",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = String::new();
    BufReader::new(node.stderr.take().unwrap())
        .read_line(&mut ready)
        .unwrap();
    assert_eq!(ready, "ready\n");
    node.kill().unwrap();
    node.wait().unwrap();
    for n in 0..4_000 {
        console_log(&line(n));
    }
}

#[test]
fn every_line_arrives_after_a_node_child_held_the_pipe() {
    if std::env::var_os(CHILD).is_some() {
        return write_after_node();
    }
    let mut writer = Command::new(std::env::current_exe().unwrap())
        .args([TEST, "--exact", "--nocapture"])
        .env(CHILD, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = writer.stdout.take().unwrap();
    // A reader that begins late: the pipe is full long before it reads.
    std::thread::sleep(Duration::from_secs(1));
    let mut all = String::new();
    pipe.read_to_string(&mut all).unwrap();
    assert!(writer.wait().unwrap().success());
    assert!(all.contains("from node\n"));
    let got: Vec<&str> = all.lines().filter(|l| l.starts_with("line ")).collect();
    assert_eq!(got.len(), 4_000);
    for (n, text) in (0..).zip(got) {
        assert_eq!(text, line(n));
    }
}
