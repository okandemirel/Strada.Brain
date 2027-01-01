//! The program run whole: the cases of `src/tests/integration/index-cli.test.ts`, what each
//! value of `STRADA_ENGINE` does with a command, `strada uninstall` behind a root flag, and a
//! supervised runtime stopped by `kill`.
#![cfg(unix)]
// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod w10_swt1_world;

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use sb_replay::TempDir;
use w10_swt1_world::{Install, repository};

struct Home {
    folder: TempDir,
}

impl Home {
    fn new() -> Self {
        let home = Home {
            folder: TempDir::new().unwrap(),
        };
        for dir in ["bin", "project/Assets", ".strada"] {
            fs::create_dir_all(home.at(dir)).unwrap();
        }
        // The launcher's preparation asks for it before any command.
        home.program("npm", "exit 0");
        home
    }

    fn at(&self, name: &str) -> String {
        format!("{}/{name}", self.folder.path())
    }

    fn program(&self, name: &str, script: &str) {
        let file = self.at(&format!("bin/{name}"));
        fs::write(&file, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn command(&self, install: &Install, engine: Option<&str>, args: &[&str]) -> Command {
        let mut command = Command::new(format!("{}/strada-program", install.root));
        // macOS keeps `lsof`, which finds the folder a process runs in, in /usr/sbin.
        command
            .args(args)
            .current_dir(&install.root)
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin:/usr/sbin", self.at("bin")),
            )
            .env("HOME", self.folder.path())
            .env("TMPDIR", self.folder.path())
            .env("STRADA_SOURCE_CHECKOUT", "false")
            .stdin(Stdio::null());
        if let Some(engine) = engine {
            command.env("STRADA_ENGINE", engine);
        }
        command
    }

    fn run(&self, install: &Install, engine: Option<&str>, args: &[&str]) -> (i32, String, String) {
        said(self.command(install, engine, args).output().unwrap())
    }
}

fn said(output: Output) -> (i32, String, String) {
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// The version is whatever `package.json` holds, `0.0.0` where that is nothing.
#[test]
fn the_version_is_printed_as_package_json_has_it() {
    let folder = TempDir::new().unwrap();
    for (package, version) in [
        (r#"{"version":"1.2.3"}"#, "1.2.3"),
        (r#"{"version":""}"#, ""),
        (r#"{"version":5}"#, "5"),
        (r#"{"version":null}"#, "0.0.0"),
        ("{}", "0.0.0"),
        ("null", "0.0.0"),
        ("{", "0.0.0"),
    ] {
        fs::write(format!("{}/package.json", folder.path()), package).unwrap();
        assert_eq!(
            sb_app::index::cli_version(&folder.path()),
            version,
            "{package}"
        );
    }
}

/// Makes `install` one that boots to the end, with an invented provider key.
fn bootable(install: &Install, home: &Home, web: u16, dashboard: u16) {
    let root = &install.root;
    let repository = repository();
    // The boot fetches the framework with git where the project has none.
    home.program("git", "exit 1");
    fs::create_dir_all(format!("{root}/.git")).unwrap();
    fs::remove_dir(format!("{root}/node_modules")).unwrap();
    symlink(
        repository.join("node_modules"),
        format!("{root}/node_modules"),
    )
    .unwrap();
    fs::create_dir_all(format!("{root}/rust/crates/sb-nodehost")).unwrap();
    symlink(
        repository.join("rust/crates/sb-nodehost/nodehost"),
        format!("{root}/rust/crates/sb-nodehost/nodehost"),
    )
    .unwrap();
    fs::write(
        format!("{root}/.env"),
        format!(
            // Built from two pieces: it is nobody's.
            "ANTHROPIC_API_KEY=sk-ant-{}\nUNITY_PROJECT_PATH={}\nWEB_CHANNEL_PORT={web}\n\
             DASHBOARD_PORT={dashboard}\nLOG_FILE={}\n",
            "invented-key-for-a-test",
            home.at("project"),
            home.at("strada.log"),
        ),
    )
    .unwrap();
}

/// The Teams channel is not ported: the boot of a `start` that names it says so.
#[test]
fn a_start_on_the_teams_channel_is_refused() {
    let (install, home) = (Install::new(), Home::new());
    bootable(&install, &home, free_port(), free_port());
    let mut command = home.command(&install, Some("rust"), &["start", "--channel", "teams"]);
    command
        .env("STRADA_SOURCE_CHECKOUT", "true")
        .env("TEAMS_APP_ID", "invented-app")
        .env("TEAMS_APP_PASSWORD", "invented-password")
        .env("HTTPS_PROXY", "http://127.0.0.1:9")
        .env("HTTP_PROXY", "http://127.0.0.1:9")
        .env("NO_PROXY", "127.0.0.1,localhost");
    let (code, out, err) = said(command.output().unwrap());
    assert_eq!(code, 1, "{out}{err}");
    let said = format!("{out}{err}");
    assert!(
        said.contains("The Teams channel is not available in this build of Strada.Brain"),
        "{said}"
    );
}

#[test]
fn surfaces_lifecycle_commands_in_the_root_help_output() {
    let (install, home) = (Install::new(), Home::new());
    let (code, out, _) = home.run(&install, Some("rust"), &["--help"]);
    assert_eq!(code, 0);
    for command in ["status", "kill", "restart"] {
        assert!(out.contains(command), "{out}");
    }
}

#[test]
fn runs_the_status_command_without_falling_back_to_the_launcher_menu() {
    let (install, home) = (Install::new(), Home::new());
    home.program("ps", "exit 0");
    let (code, out, err) = home.run(&install, Some("rust"), &["status"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("Install root:"), "{out}");
    assert!(out.contains("Version: v"), "{out}");
    assert!(!out.contains("Strada Launcher"), "{out}");
}

#[test]
fn exits_non_zero_when_an_async_command_fails() {
    let (install, home) = (Install::new(), Home::new());
    let output = home
        .command(&install, Some("rust"), &["supervise"])
        .env("STRADA_HOME", home.folder.path())
        .env("UNITY_PROJECT_PATH", home.at("no-such-project"))
        .output()
        .unwrap();
    let (code, _, err) = said(output);
    assert_eq!(code, 1);
    assert!(err.contains("Invalid configuration"), "{err}");
}

#[test]
fn shows_dedicated_help_for_kill_and_restart() {
    let (install, home) = (Install::new(), Home::new());
    let (_, kill, _) = home.run(&install, Some("rust"), &["kill", "--help"]);
    let (_, restart, _) = home.run(&install, Some("rust"), &["restart", "--help"]);
    assert!(kill.contains("Stop local Strada runtime processes for this install"));
    assert!(!kill.contains("Strada Launcher"));
    assert!(restart.contains("Restart Strada Brain for this install"));
    assert!(!restart.contains("Strada Launcher"));
}

/// Unset and `node` hand every command to the launcher on Node, untouched; `rust` runs it here.
#[test]
fn start_stop_restart_and_update_go_where_strada_engine_says() {
    let (install, home) = (Install::new(), Home::new());
    home.program(
        "node",
        "echo \"node $*\"; echo \"engine=${STRADA_ENGINE-unset}\"",
    );
    home.program("ps", "exit 0");
    for args in [
        &["start", "--help"][..],
        &["stop", "--help"],
        &["restart", "--help"],
        &["update", "--help"],
        &["kill"],
    ] {
        let handed = format!(
            "node {root}/scripts/source-launcher.mjs --wrapper-kind posix --wrapper-path {root}/strada {}\n",
            args.join(" "),
            root = install.root
        );
        for (engine, shown) in [(None, "unset"), (Some("node"), "node")] {
            let (code, out, err) = home.run(&install, engine, args);
            assert_eq!(
                (code, out, err),
                (0, format!("{handed}engine={shown}\n"), String::new())
            );
        }
        let (_, out, err) = home.run(&install, Some("rust"), args);
        assert!(!out.contains("source-launcher"), "{out}{err}");
    }
}

#[test]
fn uninstall_behind_a_root_flag_runs_the_launchers_own() {
    let (install, home) = (Install::new(), Home::new());
    home.program("node", "echo \"node $*\"; exit 3");
    let (code, out, _) = home.run(
        &install,
        Some("rust"),
        &["--web", "uninstall", "--purge-config", "--force"],
    );
    assert_eq!(
        (code, out),
        (
            3,
            format!(
                "node {}/scripts/source-launcher.mjs uninstall-command --purge-config --force\n",
                install.root
            )
        )
    );
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Waits for a state, however slow the machine.
fn wait_for(what: &str, mut reached: impl FnMut() -> bool) {
    let started = Instant::now();
    while !reached() {
        assert!(started.elapsed() < Duration::from_secs(90), "{what}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// The whole program: `supervise` starts a runtime, and `kill` stops both, so that nothing
/// restarts it. Nothing leaves the machine: the proxy the environment names takes no calls.
#[test]
fn kill_stops_a_supervisor_and_the_runtime_it_started() {
    let (install, home) = (Install::new(), Home::new());
    let (web, dashboard) = (free_port(), free_port());
    bootable(&install, &home, web, dashboard);
    let command = |args: &[&str]| {
        let mut command = home.command(&install, Some("rust"), args);
        command
            .env("STRADA_SOURCE_CHECKOUT", "true")
            .env("HTTPS_PROXY", "http://127.0.0.1:9")
            .env("HTTP_PROXY", "http://127.0.0.1:9")
            .env("NO_PROXY", "127.0.0.1,localhost");
        command
    };
    let log = home.at("supervisor.out");
    let mut supervisor = command(&["supervise"])
        .stdout(fs::File::create(&log).unwrap())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_for("the web channel", || {
        std::net::TcpStream::connect(("127.0.0.1", web)).is_ok()
    });
    wait_for("the runtime's own word", || {
        fs::read_to_string(&log).is_ok_and(|text| text.contains("Strada Brain is running!"))
    });

    // Reaped as it ends, as a supervisor's own parent would: a process nobody has waited for
    // still answers a signal.
    let pid = supervisor.id();
    let reaper = std::thread::spawn(move || supervisor.wait());
    let (code, out, err) = said(command(&["kill"]).output().unwrap());
    // Whatever `kill` did, nothing of this test stays running.
    let ended = {
        let started = Instant::now();
        while !reaper.is_finished() && started.elapsed() < Duration::from_secs(60) {
            std::thread::sleep(Duration::from_millis(200));
        }
        reaper.is_finished()
    };
    if !ended {
        // SAFETY: signals the child this test started, which nobody has reaped.
        #[allow(unsafe_code)]
        unsafe {
            libc::kill(libc::pid_t::try_from(pid).unwrap(), libc::SIGKILL);
        }
    }
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains(&format!("Stopped PID {pid}.")), "{out}{err}");
    assert!(ended, "the supervisor stayed: {out}{err}");
    wait_for("the runtime to let the port go", || {
        std::net::TcpStream::connect(("127.0.0.1", web)).is_err()
    });
}
