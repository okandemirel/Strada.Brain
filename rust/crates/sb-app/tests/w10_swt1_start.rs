//! `startApp` over a `bootstrap` the test passes: what it is called with, and how a start that
//! fails or is refused ends.
// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::fs;
use std::rc::Rc;

use sb_app::core::shutdown_handlers::system::SystemProcess;
use sb_app::index::start::{Boot, Running, start_app};
use sb_app::index::{Cli, Leave, Output};
use sb_contracts::AppError;
use sb_instance::core::runtime_lock::{AcquireOptions, AcquireResult, acquire_runtime_lock};
use sb_log::runtime_paths::{Env, RuntimePaths};
use sb_net::common::env_proxy::install_env_proxy;
use sb_replay::TempDir;
use sb_rt::{Task, start};

#[derive(Default)]
struct Said(RefCell<Vec<String>>);

impl Output for Said {
    fn log(&self, line: &str) {
        self.0.borrow_mut().push(line.to_owned());
    }

    fn error(&self, line: &str) {
        self.0.borrow_mut().push(format!("error: {line}"));
    }
}

/// A configured home of its own.
struct World {
    folder: TempDir,
    said: Rc<Said>,
}

impl World {
    fn new() -> Self {
        let folder = TempDir::new().unwrap();
        fs::create_dir_all(format!("{}/project/Assets", folder.path())).unwrap();
        World {
            folder,
            said: Rc::default(),
        }
    }

    fn home(&self) -> String {
        self.folder.path()
    }

    fn env(&self) -> Env {
        let home = self.home();
        let mut env: Env = [
            // Built from two pieces: it is nobody's.
            (
                "ANTHROPIC_API_KEY",
                format!("sk-ant-{}", "invented-key-for-a-test"),
            ),
            ("UNITY_PROJECT_PATH", format!("{home}/project")),
            ("LOG_FILE", format!("{home}/strada.log")),
            ("MEMORY_DB_PATH", format!("{home}/memory")),
            ("HOME", home.clone()),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect();
        // `os.homedir()` there.
        if cfg!(windows) {
            env.insert("USERPROFILE".to_owned(), home);
        }
        env
    }

    fn cli(&self, boot: Boot) -> Rc<Cli> {
        let env = self.env();
        Rc::new(Cli {
            env: RefCell::new(env.clone()),
            paths: RuntimePaths {
                install_root: self.home(),
                config_root: self.home(),
                source_checkout: false,
            },
            module_dir: format!("{}/dist/core", self.home()),
            widths: Default::default(),
            output: self.said.clone(),
            env_proxy: install_env_proxy(&|_| None),
            process: Rc::new(SystemProcess::new(env)),
            armed: Rc::new(Cell::new(true)),
            boot,
        })
    }

    fn lock(&self) -> AcquireOptions {
        AcquireOptions {
            install_root: self.home(),
            config_root: self.home(),
            channel_type: "cli".to_owned(),
            logger: None,
            pauses: None,
        }
    }

    fn said(&self) -> Vec<String> {
        self.said.0.borrow().clone()
    }
}

/// Fails with `message`, keeping what it was asked.
fn failing(message: &'static str, asked: Rc<RefCell<Vec<(String, bool)>>>) -> Boot {
    Rc::new(move |_, options| {
        asked
            .borrow_mut()
            .push((options.channel_type.clone(), options.daemon_mode));
        start(async move { Err(AppError::new(message)) })
    })
}

#[test]
fn a_boot_that_fails_exits_1_and_leaves_the_install_unlocked() {
    let world = World::new();
    let asked = Rc::new(RefCell::new(Vec::new()));
    let cli = world.cli(failing("no boot", asked.clone()));
    let options = world.lock();
    let (ended, free) = sb_rt::run(async move {
        let ended = start_app(cli, "cli".to_owned(), true, None).await;
        let free = matches!(
            start(acquire_runtime_lock(options)).await.unwrap(),
            AcquireResult::Acquired(_)
        );
        (ended, free)
    })
    .unwrap();
    assert_eq!(ended, Err(Leave::Exit(1)));
    assert!(free);
    assert_eq!(*asked.borrow(), [("cli".to_owned(), true)]);
}

#[test]
fn a_held_lock_is_named_and_nothing_is_booted() {
    let world = World::new();
    let asked = Rc::new(RefCell::new(Vec::new()));
    let cli = world.cli(failing("unreachable", asked.clone()));
    let options = world.lock();
    let ended = sb_rt::run(async move {
        let held = start(acquire_runtime_lock(options)).await.unwrap();
        assert!(matches!(held, AcquireResult::Acquired(_)));
        start_app(cli, "cli".to_owned(), false, None).await
    })
    .unwrap();
    assert_eq!(ended, Err(Leave::Exit(1)));
    assert!(asked.borrow().is_empty());
    let said = world.said();
    let first = format!(
        "error: Strada is already running for this install (PID {}, channel cli, started ",
        std::process::id()
    );
    assert!(
        said.first().is_some_and(|l| l.starts_with(&first)),
        "{said:?}"
    );
}

#[test]
fn an_unknown_channel_is_refused_before_the_lock_and_the_boot() {
    let world = World::new();
    let asked = Rc::new(RefCell::new(Vec::new()));
    let cli = world.cli(failing("unreachable", asked.clone()));
    let ended = sb_rt::run(start_app(cli, "bogus".to_owned(), false, None)).unwrap();
    assert_eq!(ended, Err(Leave::Exit(1)));
    assert!(asked.borrow().is_empty());
}

#[test]
fn a_started_app_is_kept_and_holds_the_lock() {
    let world = World::new();
    let booted = Rc::new(Cell::new(false));
    let cli = {
        let booted = booted.clone();
        world.cli(Rc::new(move |_, _| {
            booted.set(true);
            start(async {
                Ok(Running {
                    shutdown: Rc::new(Task::pending),
                })
            })
        }))
    };
    let armed = cli.armed.clone();
    let options = world.lock();
    let (ended, held) = sb_rt::run(async move {
        let running = start(start_app(cli, "cli".to_owned(), false, None));
        sb_rt::idle().await;
        let held = matches!(
            start(acquire_runtime_lock(options)).await.unwrap(),
            AcquireResult::Refused { .. }
        );
        (running.is_settled(), held)
    })
    .unwrap();
    assert!(booted.get());
    assert!(!ended, "startApp never returns once the app is up");
    assert!(held);
    assert!(!armed.get(), "the startup rejection handler is removed");
}

/// The wizard is what a start without a configuration waits on; its port is checked first.
#[test]
fn a_wizard_port_out_of_range_is_thrown() {
    let world = World::new();
    let cli = world.cli(failing("unreachable", Rc::default()));
    cli.env.borrow_mut().remove("UNITY_PROJECT_PATH");
    cli.env
        .borrow_mut()
        .insert("SETUP_WIZARD_PORT".to_owned(), "70000".to_owned());
    let ended = sb_rt::run(start_app(cli, "web".to_owned(), false, None)).unwrap();
    assert_eq!(
        ended,
        Err(Leave::Thrown(
            "options.port should be >= 0 and < 65536. Received type number (70000).".to_owned()
        ))
    );
    // The address printed before that is the usual one, whatever the port.
    let open = world.said();
    let open = open.iter().find(|line| line.starts_with("Open ")).unwrap();
    assert!(
        open.starts_with("Open http://127.0.0.1:70000/?strada-setup=1&t="),
        "{open}"
    );
}
