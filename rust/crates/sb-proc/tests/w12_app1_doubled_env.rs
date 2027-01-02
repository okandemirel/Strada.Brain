//! W12-APP1, W1-PROC.5: a name the inherited environment holds twice keeps its first value, as
//! Node reads it (`rust/fixtures/sb-proc/W12-APP1-doubled.ts`).
#![cfg(unix)]
// Test code may unwrap; the block is handed to `execve` between `fork` and `exec`.
#![allow(clippy::unwrap_used, unsafe_code)]

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::process::Command;

use sb_proc::host::{Host, SystemHost};
use sb_replay::Outcome;

const CHILD: &str = "SB_W12_APP1_DOUBLED";

/// Run by the test below, in a process started with the doubled block.
#[test]
fn child_prints_what_it_reads() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let read: Vec<String> = SystemHost::default()
        .env()
        .into_iter()
        .filter(|(name, _)| name == "X")
        .map(|(_, value)| value)
        .collect();
    println!("\nread={}", read.join(","));
}

#[test]
fn a_name_the_environment_holds_twice_keeps_its_first_value() {
    let cases = sb_replay::load(std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-proc/W12-APP1-doubled.json"
    )))
    .unwrap();
    let Outcome::Ok(recorded) = &cases[0].expect else {
        panic!("recorded as a failure");
    };
    let first = recorded.as_array().unwrap()[0].as_str().unwrap();

    let program = std::env::current_exe().unwrap();
    let text = |bytes: &[u8]| CString::new(bytes).unwrap();
    let path = text(program.as_os_str().as_bytes());
    let args = [
        path.clone(),
        text(b"--exact"),
        text(b"child_prints_what_it_reads"),
        text(b"--nocapture"),
    ];
    let block = [
        text(b"X=1"),
        text(b"X=2"),
        text(format!("{CHILD}=1").as_bytes()),
    ];
    // The pointer lists are made here: the forked child allocates nothing.
    let list = |items: &[CString]| -> Vec<usize> {
        items
            .iter()
            .map(|item| item.as_ptr() as usize)
            .chain([0])
            .collect()
    };
    let (argv, envp) = (list(&args), list(&block));
    let mut command = Command::new(&program);
    // SAFETY: only `execve` runs in the child, over strings and lists made before the fork that
    // live until the command has run.
    unsafe {
        command.pre_exec(move || {
            libc::execve(path.as_ptr(), argv.as_ptr().cast(), envp.as_ptr().cast());
            Err(std::io::Error::last_os_error())
        });
    }
    let output = command.output().unwrap();
    // `args` and `block` are pointed into until here.
    drop((args, block));
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(
        said.lines()
            .any(|line| line == format!("read={}", first.to_string_lossy())),
        "{said}"
    );
}
