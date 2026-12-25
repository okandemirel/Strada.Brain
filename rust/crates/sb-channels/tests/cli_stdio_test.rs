//! The terminal channel over this process's own standard input and output: the test binary runs
//! itself with a pipe for each. What it must print was taken from the original run by Node
//! 26.15.0 on the same input.
#![allow(clippy::unwrap_used)]

use std::io::Write;
use std::process::{Command, Stdio};
use std::rc::Rc;

use sb_channels::channels::cli::repl::{CliChannel, ProcessSignals};
use sb_channels::channels::cli::stdio::StdTerminal;
use sb_contracts::channels::channel_core_interface::{IChannelCore, IChannelReceiver};
use sb_rt::{Task, set_timeout};

const CHILD: &str = "SB_CHANNELS_TEST_STDIO";
const GREETING: &str = "\n=== Strada Brain CLI ===\n\
Type your messages below. Type 'exit' or 'quit' to stop.\n\nyou> ";

/// Stands for the daemon's SIGINT handler; the test ends at the last call it waits for.
struct Signals {
    left: std::cell::Cell<usize>,
    done: Task<()>,
}

impl ProcessSignals for Signals {
    fn sigint_listener_count(&self) -> usize {
        1
    }
    fn emit_sigint(&self) {
        println!("SIGINT");
        self.left.set(self.left.get() - 1);
        if self.left.get() == 0 {
            self.done.settle(());
        }
    }
    fn kill_self_with_sigint(&self) {
        unreachable!("a listener is there");
    }
}

/// What the channel prints for `input`, until SIGINT was raised `signals` times.
fn printed(name: &str, input: &str, signals: usize) -> Option<String> {
    if std::env::var_os(CHILD).is_some() {
        sb_rt::run(async move {
            let process = Rc::new(Signals {
                left: std::cell::Cell::new(signals),
                done: Task::pending(),
            });
            let channel = CliChannel::new(Rc::new(StdTerminal), process.clone());
            channel.on_message(Rc::new(|msg| {
                println!("H {}", msg.text.to_string_lossy());
                Box::pin(async { Ok(()) })
            }));
            // A signal that never comes fails the test, not the run.
            let late = process.done.clone();
            let _timer = set_timeout(5_000.0, move || late.settle(()));
            channel.connect().await.unwrap();
            process.done.clone().await;
        })
        .unwrap();
        println!("<end>");
        return None;
    }
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(CHILD, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // In one write, so that it arrives as one chunk.
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    let out = String::from_utf8(output.stdout).unwrap();
    let (_, rest) = out.split_once(GREETING).unwrap();
    let (shown, _) = rest.split_once("<end>").unwrap();
    Some(shown.to_owned())
}

#[test]
fn lines_after_exit_in_the_same_chunk_still_arrive() {
    let name = "lines_after_exit_in_the_same_chunk_still_arrive";
    if let Some(out) = printed(name, "one\nexit\n👍\nexit\n", 2) {
        assert_eq!(
            out,
            "you> H one\n\nStrada Brain CLI disconnected.\n\nNo recent response to give feedback \
             on.\n\n\nStrada Brain CLI disconnected.\nSIGINT\nSIGINT\n"
        );
    }
}

#[test]
fn the_end_of_the_input_ends_the_last_line_and_shuts_down_after_it() {
    let name = "the_end_of_the_input_ends_the_last_line_and_shuts_down_after_it";
    if let Some(out) = printed(name, "one\ntwo", 1) {
        assert_eq!(
            out,
            "you> H one\nyou> you> H two\n\nStdin closed (EOF). Finishing the in-flight message \
             before shutting down...\n\nStdin closed (EOF). Shutting down CLI...\nSIGINT\n"
        );
    }
}
