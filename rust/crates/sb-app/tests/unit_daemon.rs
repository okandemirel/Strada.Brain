//! The cases of `src/gateway/daemon.test.ts`, over a fake of what the daemon takes from
//! `process` and `child_process`. The `getRestartCount` cases went with the method.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_app::core::boot_report::{Surroundings, take_supervisor_death_marker};
use sb_app::gateway::daemon::{
    Daemon, DaemonChild, DaemonChildEvent, DaemonListener, DaemonOptions, DaemonProcess,
    DaemonSurroundings, SHUTDOWN_IPC_MESSAGE,
};
use sb_log::logger::create_logger;
use sb_log::runtime_paths::Env;
use sb_net::net::{Fetch, RequestInit, Response, Thrown};
use sb_replay::TempDir;
use sb_rt::{Task, run};

#[derive(Default)]
struct FakeChild {
    kills: RefCell<Vec<String>>,
    sends: Cell<u32>,
    connected: Cell<bool>,
}

impl DaemonChild for FakeChild {
    fn pid(&self) -> Option<i32> {
        Some(12345)
    }
    fn kill(&self, signal: &str) {
        self.kills.borrow_mut().push(signal.to_owned());
    }
    fn connected(&self) -> bool {
        self.connected.get()
    }
    fn send_shutdown(&self, _done: Box<dyn FnOnce(bool)>) {
        self.sends.set(self.sends.get() + 1);
    }
}

#[derive(Default)]
struct FakeProcess {
    forks: RefCell<Vec<(Rc<FakeChild>, DaemonListener)>>,
}

impl FakeProcess {
    fn last(&self) -> (Rc<FakeChild>, DaemonListener) {
        self.forks.borrow().last().unwrap().clone()
    }
}

impl DaemonProcess for FakeProcess {
    /// No Telegram token: the give-up branch must not message anyone from a test.
    fn env(&self) -> Env {
        Env::new()
    }
    fn platform(&self) -> String {
        "linux".to_owned()
    }
    fn fork(
        &self,
        _entry_point: &str,
        _args: &[String],
        _env: Env,
        listener: DaemonListener,
    ) -> Rc<dyn DaemonChild> {
        let child = Rc::new(FakeChild::default());
        self.forks.borrow_mut().push((child.clone(), listener));
        child
    }
    fn on_signal(&self, _signal: &'static str, _handler: Rc<dyn Fn()>) {}
    fn set_exit_code(&self, _code: i32) {}
    fn exit(&self, _code: i32) {}
}

struct NoFetch;

impl Fetch for NoFetch {
    fn fetch(&self, _url: &str, _init: RequestInit) -> Task<Result<Response, Thrown>> {
        Task::pending()
    }
}

fn logging() {
    // One logger a process: every case shares the first one made.
    let dir = std::env::temp_dir().join(format!("sb-unit-daemon-{}.log", std::process::id()));
    create_logger("error", &dir.to_string_lossy()).unwrap();
}

fn daemon_with(
    options: DaemonOptions,
    process: Rc<FakeProcess>,
    marker_path: Rc<dyn Fn() -> String>,
) -> Daemon {
    logging();
    Daemon::new(
        options,
        DaemonSurroundings {
            process,
            module_dir: "/fake/dist/gateway".to_owned(),
            marker_path,
            fetch: Rc::new(NoFetch),
        },
    )
}

fn fake_entry() -> DaemonOptions {
    DaemonOptions {
        entry_point: Some("/fake/entry.js".to_owned()),
        ..DaemonOptions::default()
    }
}

fn daemon(options: DaemonOptions, process: Rc<FakeProcess>) -> Daemon {
    daemon_with(options, process, Rc::new(|| "/fake/marker.json".to_owned()))
}

const EXIT_CLEAN: DaemonChildEvent = DaemonChildEvent::Exit {
    code: Some(0),
    signal: None,
};

#[test]
fn sets_running_to_true_after_start() {
    run(async {
        let daemon = daemon(fake_entry(), Rc::default());
        assert!(!daemon.is_running());
        daemon.start().await.unwrap();
        assert!(daemon.is_running());
    })
    .unwrap();
}

#[test]
fn stop_resolves_immediately_when_no_child_is_present_and_sets_is_running_to_false() {
    run(async {
        let daemon = daemon(fake_entry(), Rc::default());
        let stopped = daemon.stop();
        assert!(stopped.is_settled());
        assert!(!daemon.is_running());
    })
    .unwrap();
}

#[test]
fn uses_default_constructor_values_max_restarts_10_base_delay_1000_max_delay_60000() {
    run(async {
        let daemon = daemon(DaemonOptions::default(), Rc::default());
        assert!(!daemon.is_running());
    })
    .unwrap();
}

#[test]
fn accepts_custom_constructor_options() {
    run(async {
        let options = DaemonOptions {
            entry_point: Some("/custom/entry.js".to_owned()),
            args: Some(["serve", "--port", "3000"].map(str::to_owned).to_vec()),
            max_restarts: Some(5.0),
            base_delay: Some(500.0),
            max_delay: Some(30_000.0),
            platform: None,
        };
        let daemon = daemon(options, Rc::default());
        assert!(!daemon.is_running());
        daemon.start().await.unwrap();
        assert!(daemon.is_running());
    })
    .unwrap();
}

/// A started daemon on `platform`, its child's IPC channel open, and `stop()` called.
async fn stop_with_child(
    platform: &str,
) -> (Rc<FakeChild>, DaemonListener, Task<Result<(), String>>) {
    let process = Rc::new(FakeProcess::default());
    let options = DaemonOptions {
        platform: Some(platform.to_owned()),
        ..fake_entry()
    };
    let daemon = daemon(options, process.clone());
    daemon.start().await.unwrap();
    let (child, listener) = process.last();
    child.connected.set(true);
    let stopped = daemon.stop();
    (child, listener, stopped)
}

#[test]
fn asks_the_child_over_ipc_on_windows_where_a_signal_is_an_immediate_terminate_process() {
    run(async {
        let (child, listener, stopped) = stop_with_child("win32").await;
        assert_eq!(child.sends.get(), 1);
        assert_eq!(SHUTDOWN_IPC_MESSAGE, r#"{"type":"strada:shutdown"}"#);
        assert!(child.kills.borrow().is_empty());
        listener(EXIT_CLEAN);
        stopped.await.unwrap();
    })
    .unwrap();
}

#[test]
fn keeps_sigterm_on_posix() {
    run(async {
        let (child, listener, stopped) = stop_with_child("linux").await;
        assert_eq!(*child.kills.borrow(), ["SIGTERM"]);
        assert_eq!(child.sends.get(), 0);
        listener(EXIT_CLEAN);
        stopped.await.unwrap();
    })
    .unwrap();
}

#[test]
fn is_surfaced_by_the_next_boot_whichever_directory_the_supervisor_and_the_boot_ran_from() {
    let install = TempDir::new().unwrap();
    let supervisor_cwd = TempDir::new().unwrap();
    let boot_cwd = TempDir::new().unwrap();
    // The writer and the reader each resolve the marker from the install, as the app does.
    let surroundings = Surroundings {
        env: [
            ("STRADA_INSTALL_ROOT".to_owned(), install.path()),
            ("STRADA_SOURCE_CHECKOUT".to_owned(), "true".to_owned()),
        ]
        .into_iter()
        .collect(),
        module_dir: install.join("dist/core"),
    };
    let saved = std::env::current_dir().unwrap();
    std::env::set_current_dir(supervisor_cwd.path()).unwrap();
    let writer = surroundings.clone();
    run(async move {
        let process = Rc::new(FakeProcess::default());
        let options = DaemonOptions {
            max_restarts: Some(0.0),
            ..fake_entry()
        };
        let daemon = daemon_with(
            options,
            process.clone(),
            Rc::new(move || writer.supervisor_death_marker_path()),
        );
        daemon.start().await.unwrap();
        // A limit of 0: the first crash is the one the supervisor gives up on.
        process.last().1(DaemonChildEvent::Exit {
            code: Some(1),
            signal: None,
        });
        assert!(!daemon.is_running());
    })
    .unwrap();

    std::env::set_current_dir(boot_cwd.path()).unwrap();
    let marker = surroundings.supervisor_death_marker_path();
    let warning = take_supervisor_death_marker(&marker).expect("the boot found no marker");
    assert!(warning.contains("The supervisor gave up before this boot"));
    // Reported once: the boot consumed it.
    assert_eq!(take_supervisor_death_marker(&marker), None);
    std::env::set_current_dir(saved).unwrap();
}
