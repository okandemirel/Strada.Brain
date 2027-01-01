//! W10-WIN3: the supervisor's children on Windows. Node asks its child to stop over the IPC
//! channel of `fork`; the Rust supervisor does so over a pipe, and ends a child with the signal
//! the original reads. Unix has its channel cases in the daemon replay.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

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
    fn ended(stop: impl FnOnce(&dyn DaemonChild) + 'static) -> (Option<i32>, Option<String>) {
        let mut env: Env = std::env::vars().collect();
        env.insert(ROLE.to_owned(), "1".to_owned());
        let this = std::env::current_exe().unwrap();
        sb_rt::run(async move {
            let process = SystemProcess::new(env.clone(), String::new(), Vec::new());
            let exit: Task<(Option<i32>, Option<String>)> = Task::pending();
            let heard = exit.clone();
            let child = process.fork(
                this.to_str().unwrap(),
                &[CHILD.to_owned(), "--exact".to_owned()],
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
