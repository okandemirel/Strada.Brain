//! W10-WIN3: the supervisor's children on Windows. Node asks its child to stop over the IPC
//! channel of `fork`; the Rust supervisor does so over a pipe, and ends a child with the signal
//! the original reads. Unix has its channel cases in the daemon replay.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::rc::Rc;

use sb_app::gateway::daemon::{DaemonChildEvent, DaemonProcess, SystemProcess};
use sb_js::json::Value;
use sb_log::runtime_paths::Env;
use sb_replay::{Case, Outcome, assert_replay};
use sb_rt::Task;

const LEAVES_WITH: &str = "STRADA_TEST_LEAVES_WITH";

/// The child's part: it leaves with the code it is given. Nothing when run as a test.
#[test]
fn child_that_leaves() {
    if let Ok(code) = std::env::var(LEAVES_WITH) {
        std::process::exit(code.parse().unwrap());
    }
}

/// `fixtures/sb-app/W10-WIN3/record-exit-codes.ts`: Windows keeps all 32 bits of a code, and the
/// original reads them unsigned.
#[test]
fn the_recorded_exit_codes_replay_equal() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-app/W10-WIN3/exit-codes.json");
    let report = assert_replay(&fixture, |case: &Case| {
        let mut env: Env = std::env::vars().collect();
        let code = case.input.as_number().unwrap();
        env.insert(LEAVES_WITH.to_owned(), code.to_string());
        let this = std::env::current_exe().unwrap();
        let before = if cfg!(unix) { "/usr/bin/env" } else { "" };
        let (code, signal) = sb_rt::run(async move {
            let process = SystemProcess::new(env.clone(), before.to_owned(), Vec::new());
            let exit = Task::pending();
            let heard = exit.clone();
            let _child = process.fork(
                this.to_str().unwrap(),
                &["child_that_leaves".to_owned(), "--exact".to_owned()],
                env,
                Rc::new(move |event| {
                    if let DaemonChildEvent::Exit { code, signal } = event {
                        heard.settle((code, signal));
                    }
                }),
            );
            exit.await
        })
        .unwrap();
        let mut ended = sb_js::json::Object::new();
        ended.insert(
            "code",
            code.map_or(Value::Null, |c| Value::Number(c as f64)),
        );
        ended.insert("signal", signal.as_deref().map_or(Value::Null, Value::from));
        Outcome::ok(Value::Object(ended))
    });
    assert_eq!(report.total, 6, "{report}");
}

#[cfg(windows)]
mod windows {
    use std::cell::RefCell;
    use std::rc::Rc;

    use sb_app::core::shutdown_handlers::ShutdownProcess;
    use sb_app::core::shutdown_handlers::system::SystemProcess as Handlers;
    use sb_app::gateway::daemon::{DaemonChild, DaemonChildEvent, DaemonProcess, SystemProcess};
    use sb_log::runtime_paths::Env;
    use sb_rt::Task;

    const ROLE: &str = "STRADA_TEST_CHILD";
    const CHILD: &str = "windows::child_of_the_supervisor";

    const INTERRUPTED: &str = "STRADA_TEST_INTERRUPTED";
    const IN_JOB: &str = "STRADA_TEST_IN_JOB";

    /// Ctrl+C in this process's own console.
    #[allow(unsafe_code)]
    fn interrupt() {
        use windows_sys::Win32::System::Console::{CTRL_C_EVENT, GenerateConsoleCtrlEvent};
        // SAFETY: takes two numbers; group 0 is every process of this console.
        assert!(unsafe { GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0) } != 0);
    }

    /// The child's part: it is interrupted, and once more while it hears the first. It ends with
    /// 7 when it hears the second too. Nothing when run as a test.
    #[test]
    #[allow(unsafe_code)]
    fn child_that_is_interrupted_twice() {
        let Ok(who) = std::env::var(INTERRUPTED) else {
            return;
        };
        // SAFETY: lets this process hear Ctrl+C, which whoever started the tests may have
        // switched off for its children.
        unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 0) };
        let heard = std::cell::Cell::new(false);
        let listener = move || {
            if heard.replace(true) {
                std::process::exit(7);
            }
            interrupt();
            std::thread::sleep(std::time::Duration::from_millis(500));
        };
        sb_rt::run(async move {
            if who == "handlers" {
                Handlers::new(Env::new()).on("SIGINT", Rc::new(move |_| listener()));
            } else {
                SystemProcess::new(Env::new(), String::new(), Vec::new())
                    .on_signal("SIGINT", Rc::new(listener));
            }
            sb_rt::sleep(100.0).await;
            interrupt();
            sb_rt::sleep(60_000.0).await;
        })
        .unwrap();
        std::process::exit(8);
    }

    #[test]
    fn a_second_interrupt_is_heard_while_the_first_is_handled() {
        use std::os::windows::process::CommandExt;
        for who in ["handlers", "supervisor"] {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["windows::child_that_is_interrupted_twice", "--exact"])
                .env(INTERRUPTED, who)
                .creation_flags(windows_sys::Win32::System::Threading::CREATE_NEW_CONSOLE)
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(7), "{who}");
        }
    }

    /// The child's part: it ends with the limits of the job it is in. Nothing when run as a test.
    #[test]
    #[allow(unsafe_code)]
    fn child_that_names_its_job() {
        use windows_sys::Win32::System::JobObjects::{
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            QueryInformationJobObject,
        };
        if std::env::var_os(IN_JOB).is_none() {
            return;
        }
        // SAFETY: fills one structure of its own type; no handle means the job of this process.
        let limits = unsafe {
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            QueryInformationJobObject(
                std::ptr::null_mut(),
                JobObjectExtendedLimitInformation,
                (&raw mut info).cast(),
                u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>()).unwrap(),
                std::ptr::null_mut(),
            );
            info.BasicLimitInformation.LimitFlags
        };
        std::process::exit(limits.cast_signed());
    }

    /// libuv's job: it ends the child with this process, shows no dialog for a crash, and lets
    /// the child's own children go.
    #[test]
    fn a_child_is_in_the_job_libuv_makes() {
        let exit = child_ends(IN_JOB, "windows::child_that_names_its_job", |_| {});
        assert_eq!(exit, (Some(0x3C00), None));
    }

    /// The child's part: it ends with 7 once asked to stop. Nothing when run as a test.
    #[test]
    fn child_of_the_supervisor() {
        if std::env::var_os(ROLE).is_none() {
            return;
        }
        let env: Env = std::env::vars().collect();
        sb_rt::run(async move {
            let process = Handlers::new(env);
            process.on("message", Rc::new(|_| std::process::exit(7)));
            sb_rt::sleep(60_000.0).await;
        })
        .unwrap();
        std::process::exit(8);
    }

    /// What the child told, once it is told to stop by `stop`.
    fn ended(stop: impl FnOnce(&dyn DaemonChild) + 'static) -> (Option<i64>, Option<String>) {
        child_ends(ROLE, CHILD, stop)
    }

    /// How the child whose part is the test `part`, asked for by `role`, ends.
    fn child_ends(
        role: &str,
        part: &'static str,
        stop: impl FnOnce(&dyn DaemonChild) + 'static,
    ) -> (Option<i64>, Option<String>) {
        let mut env: Env = std::env::vars().collect();
        env.insert(role.to_owned(), "1".to_owned());
        let this = std::env::current_exe().unwrap();
        sb_rt::run(async move {
            let process = SystemProcess::new(env.clone(), String::new(), Vec::new());
            let exit: Task<(Option<i64>, Option<String>)> = Task::pending();
            let heard = exit.clone();
            let child = process.fork(
                this.to_str().unwrap(),
                &[part.to_owned(), "--exact".to_owned()],
                env,
                Rc::new(move |event| {
                    if let DaemonChildEvent::Exit { code, signal } = event {
                        heard.settle((code, signal));
                    }
                }),
            );
            assert!(child.connected());
            stop(child.as_ref());
            exit.await
        })
        .unwrap()
    }

    #[test]
    fn a_child_hears_the_stop_message() {
        let failed = Rc::new(RefCell::new(None));
        let told = failed.clone();
        let exit = ended(move |child| {
            child.send_shutdown(Box::new(move |f| *told.borrow_mut() = Some(f)));
        });
        assert_eq!(exit, (Some(7), None));
        assert_eq!(*failed.borrow(), Some(false));
    }

    #[test]
    fn a_kill_reads_as_its_signal() {
        let exit = ended(|child| child.kill("SIGKILL"));
        assert_eq!(exit, (None, Some("SIGKILL".to_owned())));
    }

    /// A `node` child has no channel here, and a program that is not there says so.
    #[test]
    fn a_node_child_and_a_missing_program() {
        sb_rt::run(async {
            let env: Env = std::env::vars().collect();
            let node = SystemProcess::new(env.clone(), "node".to_owned(), Vec::new());
            let gone: Task<()> = Task::pending();
            let heard = gone.clone();
            let child = node.fork(
                "-e",
                &["0".to_owned()],
                env.clone(),
                Rc::new(move |_| heard.settle(())),
            );
            assert!(!child.connected());
            gone.await;

            let missing = SystemProcess::new(env.clone(), "no-such-program".to_owned(), Vec::new());
            let said: Task<String> = Task::pending();
            let heard = said.clone();
            let _child = missing.fork(
                "entry",
                &[],
                env,
                Rc::new(move |event| {
                    if let DaemonChildEvent::Error(message) = event {
                        heard.settle(message);
                    }
                }),
            );
            assert_eq!(said.await, "spawn no-such-program ENOENT");
        })
        .unwrap();
    }
}
