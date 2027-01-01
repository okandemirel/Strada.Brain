//! The front door against the `strada` wrapper script it stands in for: with an invented
//! launcher, the two hand Node the same arguments, streams, signals and exit status.

// Helpers of a test file are test code, which may unwrap; a controlling terminal has no safe
// form in the standard library.
#![allow(clippy::unwrap_used, unsafe_code)]

mod common;

#[cfg(unix)]
use std::ffi::OsString;
use std::fs;
#[cfg(unix)]
use std::io::{BufRead, BufReader, Read, Write};
#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::os::unix::ffi::OsStringExt;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::os::unix::process::{CommandExt, ExitStatusExt};
#[cfg(unix)]
use std::process::{Child, Command, ExitStatus, Stdio};

use common::Install;
#[cfg(unix)]
use common::{pty, spawning};
use sb_js::json::{self, Value};
#[cfg(unix)]
use sb_log::node_process::process_is_alive;
#[cfg(unix)]
use sb_replay::TempDir;

#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
enum Front {
    /// The Rust binary.
    Door,
    /// The `strada` script of this checkout, which is what users run today.
    Wrapper,
}

#[cfg(unix)]
const BOTH: [Front; 2] = [Front::Door, Front::Wrapper];

fn install() -> Install {
    let install = Install::new();
    fs::write(
        install.dir.join("scripts/source-launcher.mjs"),
        include_str!("launcher-stub.mjs"),
    )
    .unwrap();
    let wrapper = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../strada");
    fs::copy(wrapper, install.dir.join("strada")).unwrap();
    install
}

#[cfg(unix)]
impl Install {
    fn command(&self, front: Front) -> Command {
        let mut command = match front {
            Front::Door => Command::new(self.program()),
            Front::Wrapper => Command::new(self.dir.join("strada")),
        };
        command
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", self.dir.path())
            .current_dir(self.dir.path());
        command
    }
}

#[cfg(unix)]
struct Ran {
    pid: u32,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    status: ExitStatus,
}

#[cfg(unix)]
fn run(mut command: Command, stdin: &[u8]) -> Ran {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let guard = spawning();
    let mut child = command.spawn().unwrap();
    drop(guard);
    let pid = child.id();
    // A program that leaves without reading is not a failure of this test.
    let _ = child.stdin.take().unwrap().write_all(stdin);
    let output = child.wait_with_output().unwrap();
    Ran {
        pid,
        stdout: output.stdout,
        stderr: output.stderr,
        status: output.status,
    }
}

fn strings(value: &Value) -> Vec<String> {
    let items = value.as_array().unwrap();
    items
        .iter()
        .map(|v| v.as_str().unwrap().to_string_lossy())
        .collect()
}

#[cfg(unix)]
#[test]
fn arguments_streams_environment_and_exit_code_reach_node_as_the_wrapper_passes_them() {
    let install = install();
    let stdin: Vec<u8> = (0..=255).cycle().take(200_000).collect();
    let args = [
        "echo", "3", "--web", "preset", "a b", "", "ü 😀", "--", "-x", "$HOME", "'\"",
    ];
    let seen: Vec<Value> = BOTH
        .iter()
        .map(|front| {
            let mut command = install.command(*front);
            command.args(args).env("SB_PROBE", "kept");
            let ran = run(command, &stdin);
            assert_eq!(ran.status.code(), Some(3), "{front:?}");
            assert_eq!(ran.stderr, b"on stderr\n", "{front:?}");
            let said = json::parse(&String::from_utf8(ran.stdout).unwrap()).unwrap();
            // The process that was started is the one Node answers from: `exec`, no child.
            let pid = said.get("pid").and_then(Value::as_number);
            assert_eq!(pid, Some(f64::from(ran.pid)), "{front:?}");
            said
        })
        .collect();
    for key in ["argv", "cwd", "probe", "stdin", "tty"] {
        assert_eq!(seen[0].get(key), seen[1].get(key), "{key}");
    }
    let argv = strings(seen[0].get("argv").unwrap());
    let wrapper = install.dir.join("strada");
    assert_eq!(
        argv[..4],
        ["--wrapper-kind", "posix", "--wrapper-path", &wrapper]
    );
    assert_eq!(argv[4..], args);
    assert_eq!(seen[0].get("probe"), Some(&Value::from("kept")));
    let hex = seen[0].get("stdin").and_then(Value::as_str).unwrap();
    assert_eq!(sb_js::len16(&hex.to_string_lossy()), stdin.len() * 2);
}

#[cfg(unix)]
#[test]
fn a_command_that_only_looks_like_preset_goes_to_node() {
    let install = install();
    for args in [["echo", "preset", "list"], ["echo", "--web", "preset"]] {
        let mut command = install.command(Front::Door);
        command.args(args);
        let ran = run(command, b"");
        assert!(ran.stdout.starts_with(b"{\"pid\":"), "{args:?}");
    }
}

#[cfg(unix)]
/// A script that stands for Node, so that what `exec` hands over is seen byte for byte.
fn script(install: &Install, body: &str) -> String {
    let path = install.dir.join("fake-node");
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[cfg(unix)]
#[test]
fn the_engine_switch_sends_preset_to_node_and_argument_bytes_survive() {
    let install = install();
    let node = script(&install, r#"printf '%s\0' "$@""#);
    let odd = OsString::from_vec(vec![b'a', 0xff, b'\n', 0x80]);
    let mut command = install.command(Front::Door);
    command
        .args(["preset", "set"])
        .arg(&odd)
        .env("STRADA_NODE_PATH", &node)
        .env("STRADA_ENGINE", "node");
    let ran = run(command, b"");
    assert!(ran.status.success());
    let sent: Vec<&[u8]> = ran.stdout.split(|b| *b == 0).collect();
    let launcher = install.dir.join("scripts/source-launcher.mjs");
    let wrapper = install.dir.join("strada");
    let expected: [&[u8]; 8] = [
        launcher.as_bytes(),
        b"--wrapper-kind",
        b"posix",
        b"--wrapper-path",
        wrapper.as_bytes(),
        b"preset",
        b"set",
        &[b'a', 0xff, b'\n', 0x80],
    ];
    assert_eq!(sent[..8], expected);
    assert_eq!(sent.len(), 9);
}

#[cfg(unix)]
#[test]
fn a_broken_pipe_kills_the_node_side_as_it_would_without_the_door() {
    // The door itself ignores SIGPIPE, as every Rust program does; what it becomes must not.
    let install = install();
    let node = script(&install, "kill -PIPE $$; echo survived");
    let mut command = install.command(Front::Door);
    command.arg("x").env("STRADA_NODE_PATH", &node);
    let ran = run(command, b"");
    assert_eq!(ran.status.signal(), Some(libc::SIGPIPE));
    assert_eq!(ran.stdout, b"");
}

#[cfg(unix)]
#[test]
fn descriptors_beyond_the_standard_three_stay_open() {
    let install = install();
    let node = script(&install, "echo through >&3");
    let out = install.dir.join("fd3");
    let line = format!("exec 3>'{out}'; exec '{}' x", install.program().display());
    let mut shell = Command::new("/bin/sh");
    shell
        .args(["-c", &line])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("STRADA_NODE_PATH", &node);
    assert!(run(shell, b"").status.success());
    assert_eq!(fs::read_to_string(&out).unwrap(), "through\n");
}

#[cfg(unix)]
#[test]
fn without_node_the_door_says_what_the_wrapper_says() {
    let install = install();
    let missing = install.dir.join("no-node");
    let not_runnable = install.dir.join("package.json");
    let folder = install.dir.join("scripts");
    let not_on_path = "no-such-command-of-strada".to_owned();
    for node in [missing, not_runnable, folder, not_on_path] {
        let seen: Vec<(Vec<u8>, Vec<u8>, Option<i32>)> = BOTH
            .iter()
            .map(|front| {
                let mut command = install.command(*front);
                command.arg("start").env("STRADA_NODE_PATH", &node);
                let ran = run(command, b"");
                (ran.stdout, ran.stderr, ran.status.code())
            })
            .collect();
        assert_eq!(seen[0], seen[1], "{node}");
        assert_eq!(seen[0].2, Some(1));
    }
}

#[cfg(unix)]
#[test]
fn a_node_that_is_there_and_cannot_run_fails_on_standard_error_as_in_the_wrapper() {
    let install = install();
    let not_an_interpreter = install.dir.join("package.json");
    for interpreter in ["/nonexistent/interpreter", &not_an_interpreter] {
        let path = install.dir.join("fake-node");
        fs::write(&path, format!("#!{interpreter}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        // By its path, and by its name on `PATH`.
        for node in [path.as_str(), "fake-node"] {
            let [door, wrapper] = BOTH.map(|front| {
                let mut command = install.command(front);
                let mut search = OsString::from(install.dir.path());
                search.push(":");
                search.push(std::env::var_os("PATH").unwrap());
                command
                    .arg("start")
                    .env("PATH", search)
                    .env("STRADA_NODE_PATH", node);
                run(command, b"")
            });
            for ran in [&door, &wrapper] {
                assert_eq!(ran.stdout, b"", "{node} {interpreter}");
                assert!(!ran.stderr.is_empty(), "{node} {interpreter}");
                assert!(!ran.status.success(), "{node} {interpreter}");
            }
            // The number is the shell's own; this is the one of the shell macOS ships.
            if cfg!(target_os = "macos") {
                assert_eq!(door.status, wrapper.status, "{node} {interpreter}");
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn a_ported_command_leaves_a_pipe_blocking_as_it_found_it() {
    // It stops the pipe from blocking while it runs, and the pipe is its parent's too: here
    // both output streams are one, as with `2>&1`.
    let install = install();
    let (_reader, writer) = std::io::pipe().unwrap();
    let mut command = install.command(Front::Door);
    command
        .args(["preset", "show", "free"])
        .env("STRADA_SOURCE_CHECKOUT", "false")
        .stdin(Stdio::null())
        .stdout(writer.try_clone().unwrap())
        .stderr(writer.try_clone().unwrap());
    let guard = spawning();
    let mut child = command.spawn().unwrap();
    drop(guard);
    assert!(child.wait().unwrap().success());
    // SAFETY: reads the status flags of a descriptor `writer` keeps open.
    let flags = unsafe { libc::fcntl(writer.as_raw_fd(), libc::F_GETFL) };
    assert_eq!(flags & libc::O_NONBLOCK, 0);
}

#[cfg(unix)]
fn kill(child: &Child, signal: libc::c_int) {
    // SAFETY: a signal to a child of this process that has not been waited for.
    let sent = unsafe { libc::kill(child.id() as libc::pid_t, signal) };
    assert_eq!(sent, 0);
}

#[cfg(unix)]
/// Starts a scene, waits for it to say it is ready, signals the process that was started and
/// reports what it said then and how it left.
fn signalled(
    install: &Install,
    front: Front,
    scene: &str,
    signal: libc::c_int,
) -> (String, ExitStatus) {
    let mut command = install.command(front);
    command
        .arg(scene)
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    let guard = spawning();
    let mut child = command.spawn().unwrap();
    drop(guard);
    let mut said = BufReader::new(child.stdout.take().unwrap());
    let mut ready = String::new();
    said.read_line(&mut ready).unwrap();
    assert_eq!(
        ready,
        format!("ready {} false,false,false\n", child.id()),
        "{front:?}"
    );
    kill(&child, signal);
    let mut rest = String::new();
    // Ends only when nothing holds the pipe any more: no process is left behind.
    said.read_to_string(&mut rest).unwrap();
    let pid = child.id();
    let status = child.wait().unwrap();
    assert!(!process_is_alive(f64::from(pid)), "{front:?}");
    (rest, status)
}

#[cfg(unix)]
#[test]
fn a_signal_sent_to_the_process_reaches_node() {
    let install = install();
    for front in BOTH {
        for (signal, name) in [
            (libc::SIGTERM, "SIGTERM"),
            (libc::SIGHUP, "SIGHUP"),
            (libc::SIGQUIT, "SIGQUIT"),
        ] {
            let (said, status) = signalled(&install, front, "handles", signal);
            assert_eq!(said, format!("{name}\n"), "{front:?}");
            assert_eq!(status.code(), Some(7), "{front:?} {name}");
        }
        let (said, status) = signalled(&install, front, "handles", libc::SIGINT);
        assert_eq!(said, "interrupted\ninterrupts 1\n", "{front:?}");
        assert_eq!(status.code(), Some(42), "{front:?}");
    }
}

#[cfg(unix)]
#[test]
fn a_kill_ends_the_process_with_that_signal_and_leaves_nothing_running() {
    let install = install();
    for front in BOTH {
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            let (said, status) = signalled(&install, front, "waits", signal);
            assert_eq!(said, "", "{front:?}");
            assert_eq!(status.signal(), Some(signal), "{front:?}");
        }
        for scene in ["handles", "waits"] {
            let (said, status) = signalled(&install, front, scene, libc::SIGKILL);
            assert_eq!(said, "", "{front:?}");
            assert_eq!(status.signal(), Some(libc::SIGKILL), "{front:?}");
        }
    }
}

#[cfg(unix)]
/// What is done to a command running in a terminal of its own.
#[derive(Clone, Copy)]
enum Act {
    /// The key itself: the line discipline turns it into SIGINT for the foreground group.
    CtrlC,
    /// `kill` of the process that was started.
    Kill(libc::c_int),
}

#[cfg(unix)]
/// Runs a scene as the only foreground job of a terminal of its own and acts once it is ready.
/// It returns how the process left, and what the terminal showed afterwards up to the line
/// that begins `last`, after which the program waits to be let go.
fn on_terminal(
    install: &Install,
    front: Front,
    scene: &str,
    act: Act,
    last: Option<&str>,
) -> (String, ExitStatus) {
    let mut command = install.command(front);
    command.arg(scene);
    let guard = spawning();
    let terminal = pty(80);
    command
        .stdin(Stdio::from(terminal.slave.try_clone().unwrap()))
        .stdout(Stdio::from(terminal.slave.try_clone().unwrap()))
        .stderr(Stdio::from(terminal.slave));
    // SAFETY: both calls are async signal safe, and touch nothing of this process.
    unsafe {
        command.pre_exec(|| {
            // A session of its own, whose controlling terminal is the one on standard input.
            // The constant has the request's own type on Linux, a narrower one on macOS.
            #[allow(clippy::useless_conversion)]
            let take_terminal = libc::TIOCSCTTY.into();
            if libc::setsid() == -1 || libc::ioctl(0, take_terminal, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn().unwrap();
    drop(command);
    drop(guard);

    let mut keyboard = terminal.master.try_clone().unwrap();
    let mut screen = BufReader::new(terminal.master);
    let mut shown = String::new();
    screen.read_line(&mut shown).unwrap();
    assert_eq!(
        shown,
        format!("ready {} true,true,true\r\n", child.id()),
        "{front:?}"
    );
    match act {
        Act::CtrlC => keyboard.write_all(&[3]).unwrap(),
        Act::Kill(signal) => kill(&child, signal),
    }
    let mut rest = String::new();
    if let Some(last) = last {
        while !rest.lines().any(|line| line.contains(last)) {
            assert!(
                screen.read_line(&mut rest).unwrap() > 0,
                "{front:?}: {rest:?}"
            );
        }
        keyboard.write_all(b"\n").unwrap();
    }
    // The terminal is read while the program leaves: one with unread output does not let its
    // session leader go.
    let drain = std::thread::spawn(move || common::read_all(screen));
    let status = child.wait().unwrap();
    rest.push_str(&String::from_utf8(drain.join().unwrap()).unwrap());
    (rest, status)
}

#[cfg(unix)]
#[test]
fn ctrl_c_on_a_terminal_reaches_node_once() {
    let install = install();
    let [door, wrapper] = BOTH.map(|front| {
        let last = Some("interrupts");
        on_terminal(&install, front, "handles", Act::CtrlC, last)
    });
    // The last line end is the echo of the key that let the program go.
    assert_eq!(door.0, "^Cinterrupted\r\ninterrupts 1\r\n\r\n");
    assert_eq!(door.1.code(), Some(42));
    assert_eq!((&door.0, door.1), (&wrapper.0, wrapper.1));
}

// A program a signal ends cannot be asked to wait, so what the terminal echoed of the key may
// be gone before it is read: only how it left is compared.

#[cfg(unix)]
#[test]
fn ctrl_c_ends_a_command_that_does_not_catch_it_as_an_interrupt() {
    let install = install();
    let [door, wrapper] = BOTH.map(|front| on_terminal(&install, front, "waits", Act::CtrlC, None));
    assert_eq!(door.1.signal(), Some(libc::SIGINT));
    assert_eq!(door.1, wrapper.1);
}

#[cfg(unix)]
#[test]
fn kill_on_a_terminal_reaches_node() {
    let install = install();
    let [door, wrapper] = BOTH.map(|front| {
        let act = Act::Kill(libc::SIGTERM);
        on_terminal(&install, front, "handles", act, Some("SIGTERM"))
    });
    // The last line end is the echo of the key that let the program go.
    assert_eq!(door.0, "SIGTERM\r\n\r\n");
    assert_eq!(door.1.code(), Some(7));
    assert_eq!((&door.0, door.1), (&wrapper.0, wrapper.1));

    for (scene, signal) in [
        ("waits", libc::SIGTERM),
        ("handles", libc::SIGKILL),
        ("waits", libc::SIGKILL),
    ] {
        for front in BOTH {
            let (_, status) = on_terminal(&install, front, scene, Act::Kill(signal), None);
            assert_eq!(status.signal(), Some(signal), "{front:?} {scene}");
        }
    }
}

#[cfg(unix)]
#[test]
fn through_a_linked_folder_the_door_names_the_resolved_install() {
    // The wrapper builds its paths from the name it was called by; the door from the program
    // the system says is running, links resolved. The launcher takes either.
    let install = install();
    let elsewhere = TempDir::new().unwrap();
    let link = elsewhere.join("linked");
    std::os::unix::fs::symlink(install.dir.path(), &link).unwrap();
    let seen = [("strada-rs", install.dir.path()), ("strada", link.clone())].map(|(name, root)| {
        let mut command = Command::new(format!("{link}/{name}"));
        command
            .arg("echo")
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap());
        let ran = run(command, b"");
        let said = json::parse(&String::from_utf8(ran.stdout).unwrap()).unwrap();
        let argv = strings(said.get("argv").unwrap());
        assert_eq!(argv[3], format!("{root}/strada"), "{name}");
        ran.status.code()
    });
    assert_eq!(seen, [Some(0), Some(0)]);
}

/// Windows has no `exec`: the door runs Node as its child, which gets the same arguments, streams
/// and environment, and leaves with its exit code.
#[cfg(windows)]
#[test]
fn arguments_streams_environment_and_exit_code_reach_node() {
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    let install = install();
    let stdin: Vec<u8> = (0..=255).cycle().take(200_000).collect();
    let args = [
        "echo", "3", "--web", "preset", "a b", "", "ü 😀", "--", "-x", "%PATH%", "'\"",
    ];
    let mut command = Command::new(install.program());
    command
        .args(args)
        .env("SB_PROBE", "kept")
        .env_remove("STRADA_ENGINE")
        .env_remove("STRADA_NODE_PATH")
        .current_dir(install.dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    child.stdin.take().unwrap().write_all(&stdin).unwrap();
    let ran = child.wait_with_output().unwrap();
    assert_eq!(ran.status.code(), Some(3));
    assert_eq!(ran.stderr, b"on stderr\n");
    let said = json::parse(&String::from_utf8(ran.stdout).unwrap()).unwrap();
    let argv = strings(said.get("argv").unwrap());
    assert_eq!(argv[..3], ["--wrapper-kind", "posix", "--wrapper-path"]);
    assert_eq!(argv[4..], args);
    assert_eq!(said.get("probe"), Some(&Value::from("kept")));
    let hex = said.get("stdin").and_then(Value::as_str).unwrap();
    assert_eq!(sb_js::len16(&hex.to_string_lossy()), stdin.len() * 2);
}
