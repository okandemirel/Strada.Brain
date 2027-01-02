//! A console line waits for room where the stream does not block, as `console.log` of the
//! original does on a pipe and a terminal; a plain write loses it (unit W12-APP2, M12.1).

#![cfg(unix)]
// Test code may unwrap, and starts itself.
#![allow(clippy::unwrap_used, clippy::disallowed_methods, unsafe_code)]

use std::io::Read as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use sb_codeintel::intelligence::strada_api_sync::{Console as _, StdConsole};

const CHILD: &str = "SB_W12_APP2C_CONSOLE";
const LINES: usize = 20_000;

#[test]
fn child() {
    if std::env::var(CHILD).is_err() {
        return;
    }
    for fd in [libc::STDOUT_FILENO, libc::STDERR_FILENO] {
        // SAFETY: changes the flags of a descriptor that is open.
        let set = unsafe {
            libc::fcntl(
                fd,
                libc::F_SETFL,
                libc::fcntl(fd, libc::F_GETFL) | libc::O_NONBLOCK,
            )
        };
        assert_eq!(set, 0);
    }
    for line in 0..LINES {
        StdConsole.log(&format!("out {line} of what fills the pipe"));
    }
    for line in 0..LINES {
        StdConsole.error(&format!("err {line} of what fills the pipe"));
    }
}

#[test]
fn every_line_arrives_when_the_reader_is_slow() {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child", "--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Longer than it takes to fill a pipe.
    std::thread::sleep(Duration::from_millis(300));
    let mut errors = child.stderr.take().unwrap();
    let errors = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(600));
        let mut all = String::new();
        errors.read_to_string(&mut all).unwrap();
        all
    });
    let mut output = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut output)
        .unwrap();
    let errors = errors.join().unwrap();
    assert!(child.wait().unwrap().success());
    for (stream, text) in [("out", output), ("err", errors)] {
        let arrived = text
            .lines()
            .filter(|line| line.ends_with("of what fills the pipe"))
            .count();
        assert_eq!(arrived, LINES, "{stream}");
    }
}

/// Every source that writes a console line goes through the writer that waits.
#[test]
fn no_product_source_writes_a_line_to_a_bare_stream() {
    fn scan(folder: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                scan(&path, found);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                let code: String = text.split_whitespace().collect();
                for stream in ["stdout()", "stderr()"] {
                    for path_to in ["io::", "std::io::"] {
                        for call in ["writeln!(", "write!("] {
                            if code.contains(&format!("{call}{path_to}{stream},")) {
                                found.push(format!("{}: {call}{stream}", path.display()));
                            }
                        }
                    }
                }
            }
        }
    }
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut found = Vec::new();
    for entry in std::fs::read_dir(crates).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        // Developer programs and test support, which nothing of the product runs.
        if !["sb-devtools", "sb-replay", "sb-spike", "sb-testkit"].contains(&name.as_str())
            && path.join("src").is_dir()
        {
            scan(&path.join("src"), &mut found);
        }
    }
    found.sort();
    assert!(found.is_empty(), "{found:#?}");
}
