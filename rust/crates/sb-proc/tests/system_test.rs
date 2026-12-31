//! What the machine decides and a recorded scenario cannot hold: a process without descriptors,
//! a signal that is refused, a command that never stops writing.

// Test code may unwrap; it changes the limits and the user of a process of its own.
#![allow(clippy::unwrap_used, unsafe_code)]

#[cfg(unix)]
use std::cell::RefCell;
#[cfg(unix)]
use std::process::Command;
#[cfg(unix)]
use std::rc::Rc;
#[cfg(unix)]
use std::time::{Duration, Instant};

#[cfg(unix)]
use sb_proc::daemon::deployment::bounded_process::{BoundedProcessOptions, run_bounded_process};
#[cfg(unix)]
use sb_proc::utils::execFileNoThrow::exec_file_no_throw;
use sb_proc::utils::process_runner::{RunOptions, run_process};
use sb_rt::{AbortController, AbortReason};
#[cfg(unix)]
use sb_rt::{Hooks, Thrown};

fn command(command: &str, args: &[&str], timeout_ms: f64) -> RunOptions {
    RunOptions {
        command: command.to_owned(),
        args: args.iter().map(|&arg| arg.to_owned()).collect(),
        cwd: "/".to_owned(),
        timeout_ms,
        env: None,
        max_output: None,
        signal: None,
    }
}

#[cfg(unix)]
fn bounded(options: RunOptions) -> BoundedProcessOptions {
    BoundedProcessOptions {
        command: options.command,
        args: Some(options.args),
        cwd: options.cwd,
        env: options.env,
        timeout_ms: options.timeout_ms,
        max_output_chars: 100.0,
        kill_tree_on_exit: false,
        on_spawn: None,
    }
}

#[cfg(unix)]
/// True in a process of its own that runs only the test of this name; elsewhere it starts that
/// process and waits for it.
fn alone(test: &str, prepare: impl FnOnce(&mut Command)) -> bool {
    if std::env::var_os("SB_PROC_ALONE").is_some() {
        return true;
    }
    let mut own = Command::new(std::env::current_exe().unwrap());
    own.args(["--exact", test, "--nocapture"])
        .env("SB_PROC_ALONE", "1");
    prepare(&mut own);
    let output = own.output().unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    false
}

#[test]
#[cfg(unix)] // /bin/sh and yes; windows_spawn_test has the machine's own commands
fn a_command_that_writes_without_end_waits_to_be_heard() {
    sb_rt::run(async {
        let started = Instant::now();
        let result = run_process(command("/bin/sh", &["-c", "yes"], 300.0))
            .await
            .unwrap();
        assert!(result.timed_out && result.stdout_dropped > 0);
        let result = run_bounded_process(bounded(command("/bin/sh", &["-c", "yes"], 300.0)))
            .await
            .unwrap();
        assert_eq!(result.signal.as_deref(), Some("SIGTERM"));
        // What it had written ahead would still be read long after it was killed.
        assert!(started.elapsed() < Duration::from_secs(4));
    })
    .unwrap();
}

#[test]
fn a_cancel_among_the_microtasks_comes_before_a_failed_start() {
    sb_rt::run(async {
        let controller = AbortController::new();
        let running = run_process(RunOptions {
            signal: Some(controller.signal().clone()),
            ..command("strada-no-such-binary-xyz", &[], 20_000.0)
        });
        sb_rt::detach("cancel", async move {
            sb_rt::yield_now().await;
            controller.abort(AbortReason::Aborted);
            Ok(())
        });
        let result = running.await.unwrap();
        assert_eq!(
            (result.exit_code, result.stderr.as_str()),
            (
                130,
                "spawn strada-no-such-binary-xyz ENOENT\n\
                 [cancelled: the run was stopped; the command and everything it started were killed]"
            )
        );
    })
    .unwrap();
}

#[test]
#[cfg(unix)] // bytes that are no UTF-8 and /usr/bin/env; on Windows see windows_spawn_test
fn the_environment_reaches_the_child_as_process_env_holds_it() {
    use std::os::unix::ffi::OsStrExt;
    let test = "the_environment_reaches_the_child_as_process_env_holds_it";
    if !alone(test, |own| {
        own.env("SB_BYTES", std::ffi::OsStr::from_bytes(b"a\xff"))
            .env("10", "ten")
            .env("2", "two");
    }) {
        return;
    }
    let names: Vec<_> = std::env::vars_os().map(|(name, _)| name).collect();
    let at = |name: &str| names.iter().position(|known| known == name);
    let ten_first = at("10") < at("2");
    sb_rt::run(async move {
        let script =
            "env | grep -E '^(10|2)='; printf %s \"$SB_BYTES\" | od -An -tx1 | tr -d ' \\n'";
        let args = ["-c", script];
        let given = |env| RunOptions {
            env,
            ..command("/bin/sh", &args, 20_000.0)
        };
        // Bytes that are no text went through a string.
        let own = exec_file_no_throw("/bin/sh", &args.map(str::to_owned), None, None, None)
            .await
            .unwrap();
        assert!(own.stdout.to_string_lossy().ends_with("61efbfbd"));
        let run = run_process(command("/usr/bin/env", &[], 20_000.0))
            .await
            .unwrap();
        let place = |line: &str| run.stdout.lines().position(|known| known == line).unwrap();
        // The parent's order; that of an object has the numbers sorted.
        assert_eq!(place("10=ten") < place("2=two"), ten_first);
        let inherited = run_process(given(None)).await.unwrap();
        assert!(inherited.stdout.ends_with("61efbfbd"));
    })
    .unwrap();
}

#[test]
#[cfg(unix)] // a descriptor limit, which Windows has not
fn a_run_without_descriptors_rejects_and_its_error_is_not_heard() {
    let test = "a_run_without_descriptors_rejects_and_its_error_is_not_heard";
    if !alone(test, |_| {}) {
        return;
    }
    let uncaught = Rc::new(RefCell::new(Vec::new()));
    let heard = uncaught.clone();
    let hooks = Hooks {
        uncaught: Box::new(move |thrown| heard.borrow_mut().push(thrown.0.clone())),
        ..Hooks::default()
    };
    sb_rt::run_with(hooks, async {
        // SAFETY: the limit is that of this process, which ends with this test.
        unsafe {
            let limit = libc::rlimit {
                rlim_cur: 64,
                rlim_max: 64,
            };
            assert_eq!(libc::setrlimit(libc::RLIMIT_NOFILE, &raw const limit), 0);
        }
        let mut held = Vec::new();
        while let Ok(file) = std::fs::File::open("/dev/null") {
            held.push(file);
        }
        let echo = || command("/bin/echo", &["hi"], 20_000.0);
        let run = run_process(echo());
        let run_bounded = run_bounded_process(bounded(echo()));
        let exec = exec_file_no_throw("/bin/echo", &[], None, None, None);
        drop(held);
        let error = run.await.unwrap_err();
        assert_eq!(
            (error.name(), error.code(), error.to_string().as_str()),
            (
                "TypeError",
                None,
                "Cannot read properties of undefined (reading 'setEncoding')"
            )
        );
        let error = run_bounded.await.unwrap().error.unwrap();
        assert_eq!(error.to_string(), "spawn /bin/echo EMFILE");
        let result = exec.await.unwrap();
        assert_eq!((result.exit_code, result.timed_out), (1, Some(false)));
        sb_rt::set_immediate().await;
    })
    .unwrap();
    assert_eq!(*uncaught.borrow(), ["spawn /bin/echo EMFILE"]);
}

#[test]
#[cfg(unix)] // /bin/sh, head and /dev/zero
fn nothing_hears_the_child_of_an_on_spawn_that_throws() {
    let uncaught = Rc::new(RefCell::new(Vec::new()));
    let heard = uncaught.clone();
    let hooks = Hooks {
        uncaught: Box::new(move |thrown| heard.borrow_mut().push(thrown.0.clone())),
        ..Hooks::default()
    };
    sb_rt::run_with(hooks, async {
        let dir = sb_replay::TempDir::new().unwrap();
        let throwing = |program: &str, args: &[&str]| {
            run_bounded_process(BoundedProcessOptions {
                cwd: dir.path(),
                on_spawn: Some(Box::new(|_| Err(Thrown("refused".to_owned())))),
                ..bounded(command(program, args, 20_000.0))
            })
        };
        // Little is taken in advance, and a command that writes more waits.
        let script = |bytes: usize, name: &str| format!("head -c {bytes} /dev/zero; echo > {name}");
        let little = throwing("/bin/sh", &["-c", &script(50_000, "little")]);
        let much = throwing("/bin/sh", &["-c", &script(1_000_000, "much")]);
        let missing = throwing("strada-no-such-binary-xyz", &[]);
        for run in [little, much, missing] {
            assert_eq!(run.await.unwrap_err().to_string(), "refused");
        }
        sb_rt::sleep(700.0).await;
        assert!(std::path::Path::new(&dir.join("little")).exists());
        assert!(!std::path::Path::new(&dir.join("much")).exists());
    })
    .unwrap();
    assert_eq!(
        *uncaught.borrow(),
        ["spawn strada-no-such-binary-xyz ENOENT"]
    );
}

/// The process of another user. Only root can make one here, and only Linux has the user of a
/// single thread; the reading of the answer is the same everywhere.
#[test]
#[cfg(target_os = "linux")]
fn a_signal_that_is_refused_is_an_error_of_the_child() {
    let set_user = |user: libc::uid_t| {
        let keep = libc::uid_t::MAX;
        // SAFETY: it changes the user of this thread and touches no memory.
        unsafe { libc::syscall(libc::SYS_setresuid, user, user, keep) == 0 }
    };
    // SAFETY: a question without arguments.
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let sleeper = ["-e", "$< = $> = 1; $| = 1; print 'up'; sleep 2; exit 5"];
    sb_rt::run(async move {
        let args = sleeper.map(str::to_owned);
        let exec = exec_file_no_throw("perl", &args, Some(700.0), None, None);
        let run = run_bounded_process(bounded(command("perl", &sleeper, 700.0)));
        assert!(set_user(65_534));
        let started = Instant::now();
        let exec = exec.await.unwrap();
        let run = run.await.unwrap();
        let waited = started.elapsed();
        assert!(set_user(0));
        assert_eq!(exec.stdout.to_string_lossy(), "up");
        assert_eq!((exec.exit_code, exec.timed_out), (1, Some(false)));
        assert_eq!(run.error.unwrap().to_string(), "kill EPERM");
        assert_eq!(
            (run.exit_code, run.signal.as_deref()),
            (None, Some("SIGKILL"))
        );
        assert!(run.timed_out);
        assert!(waited < Duration::from_millis(1700));
    })
    .unwrap();
}

/// `posix_spawn` has no shell to fall back to; the recording is from Linux, whose `execvp` has.
#[test]
#[cfg(target_vendor = "apple")]
fn on_macos_a_script_without_a_shebang_does_not_start() {
    use std::os::unix::fs::PermissionsExt;
    let dir = sb_replay::TempDir::new().unwrap();
    let file = dir.join("script");
    std::fs::write(&file, "printf ran\n").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    let error = sb_rt::run(async move { run_process(command(&file, &[], 20_000.0)).await });
    assert_eq!(error.unwrap().unwrap_err().to_string(), "spawn ENOEXEC");
}
