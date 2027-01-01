//! A save of the setup wizard reaches what the start it hands over to reads: the shared lookups
//! the environment of a child, and the wizard itself, which serves on. One test, in a program of its own: what is laid over the
//! environment is the whole process's.
// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod w10_set1_world;

use std::cell::{Cell, RefCell};
use std::fs;
use std::process::Command;
use std::rc::Rc;

use sb_app::core::shutdown_handlers::system::SystemProcess;
use sb_app::index::start::{Boot, Running, start_app};
use sb_app::index::{Cli, StdOutput};
use sb_contracts::AppError;
use sb_log::runtime_paths::{self, RuntimePaths};
use sb_net::common::env_proxy::install_env_proxy;
use sb_rt::{Task, start};
use w10_set1_world::{Browser, KIMI, Mock, World, free_port};

/// What the boot found: the saved key through a lookup, and what a child is given.
type Look = (Option<String>, String);

fn look() -> Look {
    #[cfg(unix)]
    let sh = "/bin/sh";
    #[cfg(windows)]
    let sh = w10_set1_world::win_fakes::sh();
    let mut child = Command::new(sh);
    runtime_paths::apply_env(&mut child);
    let said = child
        .args([
            "-c",
            "echo \"${KIMI_API_KEY-unset} ${STRADA_DAEMON_ENABLED-unset}\"",
        ])
        .output()
        .unwrap();
    (
        runtime_paths::env_var("KIMI_API_KEY"),
        String::from_utf8_lossy(&said.stdout).into_owned(),
    )
}

#[test]
fn a_saved_dotenv_reaches_the_shared_lookups_and_the_children() {
    let mut world = World::new();
    world.configuration_folder();
    let home = world.home.clone();
    for (name, value) in [
        ("LOG_FILE", format!("{home}/strada.log")),
        ("MEMORY_DB_PATH", format!("{home}/memory")),
        // As a `.env` of before would have left it. The setup owns the name, so the saved file
        // overrides it.
        ("STRADA_DAEMON_ENABLED", "of-before".to_owned()),
    ] {
        world.env.insert(name.to_owned(), value);
    }
    // What the program does before any command.
    sb_app::environment::adopt(&world.env);
    assert_eq!(
        look(),
        (None, "unset of-before\n".to_owned()),
        "before the save"
    );

    let port = free_port();
    let mut deps = world.deps();
    deps.preflight = Mock::default().preflight();
    let wizard = world.wizard(deps, port);

    let seen: Rc<RefCell<Option<Look>>> = Rc::default();
    let reached: Task<Result<(), ()>> = Task::pending();
    let (kept, done) = (seen.clone(), reached.clone());
    let boot: Boot = Rc::new(move |cli, _| {
        *kept.borrow_mut() = Some(look());
        // The map the composition is built over says the same.
        assert_eq!(
            cli.env().get("KIMI_API_KEY").map(String::as_str),
            Some(KIMI)
        );
        assert_eq!(
            cli.env().get("STRADA_DAEMON_ENABLED").map(String::as_str),
            Some("true")
        );
        done.settle(Ok(()));
        let never: Task<Result<Running, AppError>> = Task::pending();
        never
    });
    let cli = Rc::new(Cli {
        env: RefCell::new(world.env.clone()),
        paths: RuntimePaths {
            install_root: home.clone(),
            config_root: format!("{home}/.strada"),
            source_checkout: false,
        },
        module_dir: w10_set1_world::module_dir(),
        widths: Default::default(),
        output: Rc::new(StdOutput),
        env_proxy: install_env_proxy(&|_| None),
        process: Rc::new(SystemProcess::new(world.env.clone())),
        armed: Rc::new(Cell::new(true)),
        boot,
    });

    let project = home.clone();
    sb_rt::run(async move {
        wizard.listen().await.unwrap();
        // The providers whose key the wizard finds in `process.env`.
        let listed = async || Browser { port }.get("/api/providers/models").await.body;
        assert_eq!(listed().await, r#"{"providers":[]}"#);
        let reply = Browser { port }
            .save(&[
                ("UNITY_PROJECT_PATH", &project),
                ("PROVIDER_CHAIN", "kimi"),
                ("KIMI_API_KEY", KIMI),
                ("RAG_ENABLED", "false"),
            ])
            .await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        let running = wizard.clone();
        let _ = start(async move { start_app(cli, "web".to_owned(), false, Some(running)).await });
        reached.await.unwrap();
        // The wizard serves on until the app has started, and after a start that failed.
        let after = listed().await;
        assert!(after.contains(r#""name":"kimi""#), "{after}");
        wizard.shutdown().await;
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();

    assert!(
        fs::read_to_string(format!("{home}/.strada/.env"))
            .unwrap()
            .contains(KIMI)
    );
    assert_eq!(
        seen.borrow().clone(),
        Some((Some(KIMI.to_owned()), format!("{KIMI} true\n")))
    );
}
