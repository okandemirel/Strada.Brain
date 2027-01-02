//! The program run whole: the cases of `src/tests/integration/index-cli.test.ts`, what each
//! value of `STRADA_ENGINE` does with a command, `strada uninstall` behind a root flag, and a
//! supervised runtime stopped by `kill`.
// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod w10_swt1_world;
#[cfg(windows)]
#[allow(dead_code)]
#[path = "win_fakes/mod.rs"]
mod win_fakes;

use std::fs;
use std::io::Write as _;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use sb_replay::TempDir;
use w10_swt1_world::{Install, link, repository};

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
        sb_log::node_fs::set_mode(&file, 0o755).unwrap();
        #[cfg(windows)]
        win_fakes::program(std::path::Path::new(&file));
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
        if cfg!(windows) {
            let home = self.folder.path();
            command
                .env("PATH", sb_js::path::join(&[&home, "bin"]))
                .env("USERPROFILE", &home)
                .env("TEMP", &home)
                .env("TMP", &home)
                .env("STRADA_HOME", sb_js::path::join(&[&home, ".strada"]));
            for name in ["SystemRoot", "ComSpec", "PATHEXT"] {
                command.env(name, std::env::var_os(name).unwrap_or_default());
            }
        }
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
const NO_RESTART: &str = "Runtime detection is not supported on Windows. Process management \
                          commands (kill, restart, status) are unavailable.";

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
    link(
        &repository.join("node_modules"),
        &format!("{root}/node_modules"),
    );
    fs::create_dir_all(format!("{root}/rust/crates/sb-nodehost")).unwrap();
    link(
        &repository.join("rust/crates/sb-nodehost/nodehost"),
        &format!("{root}/rust/crates/sb-nodehost/nodehost"),
    );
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

/// The Teams channel was removed: a `start` that names it is refused as any unknown type.
#[test]
fn a_start_on_the_removed_teams_channel_is_refused() {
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
        said.contains("Invalid channel type: teams. Supported: web, telegram, discord, cli, slack"),
        "{said}"
    );
}

/// What a launch answers to an old `.env`: the words and the exit code of the original, each of
/// these run on both sides. Nothing here boots, and no runtime is found.
#[test]
fn a_launch_that_would_use_the_removed_teams_channel_is_refused() {
    let (install, home) = (Install::new(), Home::new());
    // The web port is taken, so that a launch that is not refused ends as well.
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let web = taken.local_addr().unwrap().port();
    bootable(&install, &home, web, free_port());
    home.program("ps", "exit 0");
    home.program("lsof", "exit 1");
    let dotenv = format!("{}/.env", install.root);
    let base = fs::read_to_string(&dotenv).unwrap();
    let in_env = |raw: &str| format!("Invalid channel type in DEFAULT_CHANNEL: {raw}.");
    let named = |channel: &str| format!("Invalid channel type: {channel}.");
    for (value, raw) in [("web,teams", "web,teams"), ("Teams", "teams")] {
        fs::write(
            &dotenv,
            format!(
                "{base}DEFAULT_CHANNEL={value}\nTEAMS_APP_ID=invented-app\nTEAMS_APP_TYPE=neither\n"
            ),
        )
        .unwrap();
        for (args, refusal) in [
            (&[][..], in_env(raw)),
            (&["--daemon"], in_env(raw)),
            (&["restart"], in_env(raw)),
            // An empty channel is none, and the saved one is looked at.
            (&["restart", "--channel", ""], in_env(raw)),
            // A named channel is judged itself, whatever is saved.
            (&["restart", "--channel", "teams"], named("teams")),
        ] {
            let mut command = home.command(&install, Some("rust"), args);
            command.env("STRADA_SOURCE_CHECKOUT", "true");
            let wanted = if cfg!(windows) && args.first() == Some(&"restart") {
                // `restart` ends at its warning there, before any channel is looked at.
                (0, String::new(), format!("{NO_RESTART}\n"))
            } else {
                (
                    1,
                    String::new(),
                    format!("{refusal} Supported: web, telegram, discord, cli, slack\n"),
                )
            };
            assert_eq!(said(command.output().unwrap()), wanted, "{value} {args:?}");
        }
    }
}

/// `--teams` is no option any more, before a command name or alone.
#[test]
fn the_flag_of_the_removed_teams_channel_is_an_unknown_option() {
    let (install, home) = (Install::new(), Home::new());
    for args in [
        &["--teams"][..],
        &["--teams", "--daemon"],
        &["--teams", "preset", "list"],
    ] {
        assert_eq!(
            home.run(&install, Some("rust"), args),
            (
                1,
                String::new(),
                "error: unknown option '--teams'\n".to_owned()
            ),
            "{args:?}"
        );
    }
}

/// A name that stands only in `.env` is in `process.env`: a lookup of the shared kind finds
/// `NODE_ENV=test` there, and the Unity sign-in refuses before it starts anything.
#[test]
fn a_name_of_the_dotenv_reaches_a_product_lookup() {
    let (install, home) = (Install::new(), Home::new());
    // Not a source checkout, so the configuration root is `~/.strada`.
    fs::write(home.at(".strada/.env"), "NODE_ENV=test\n").unwrap();
    // Should the name not arrive, what runs is this and nothing of the machine's.
    home.program("unity", "exit 1");
    let mut command = home.command(&install, Some("rust"), &["unity-link"]);
    command.env("STRADA_UNITY_BIN", home.at("bin/unity"));
    let (code, out, err) = said(command.output().unwrap());
    assert_eq!(code, 1, "{out}{err}");
    assert!(out.contains("refused under test"), "{out}{err}");
}

/// Runs `doctor` with this `.env`. Its `npm root -g` is a child that is given `process.env`, and
/// the fake `npm` notes its environment.
fn doctor_with(dotenv: &str) -> (String, String) {
    let (install, home) = (Install::new(), Home::new());
    fs::write(home.at(".strada/.env"), dotenv).unwrap();
    home.program(
        "npm",
        "[ \"$1\" = root ] && env > \"$HOME/npm.env\"; exit 0",
    );
    home.program("node", NODE);
    let mut command = home.command(&install, Some("rust"), &["doctor"]);
    command
        .env("STRADA_LAUNCHER_PATH", "/of/an/outer/launcher")
        .env("HTTPS_PROXY", "http://127.0.0.1:9")
        .env("HTTP_PROXY", "http://127.0.0.1:9")
        .env("NO_PROXY", "127.0.0.1,localhost");
    let (_, out, err) = said(command.output().unwrap());
    let seen = fs::read_to_string(home.at("npm.env")).unwrap_or_default();
    // On Windows the wrapper that ran the program names itself, and that name stands.
    let launcher = if cfg!(windows) {
        "/of/an/outer/launcher".to_owned()
    } else {
        format!(
            "{}/strada",
            sb_log::node_fs::canonicalize(&install.root)
                .unwrap()
                .display()
        )
    };
    // Windows starts no `npm.cmd` without a shell, here as in the original, so no `npm` of
    // `.env`'s run notes anything there.
    if !cfg!(windows) {
        assert!(
            seen.contains(&format!("STRADA_LAUNCHER_PATH={launcher}\n")),
            "{seen}{out}{err}"
        );
    }
    (format!("{out}{err}"), seen)
}

/// A Node that says where it is, and that an unknown `NODE_OPTIONS` stops, as Node's own does.
const NODE: &str = "[ -n \"$NODE_OPTIONS\" ] && exit 9\n\
                    [ \"$1\" = -p ] && { echo /the/real/node; exit 0; }\n\
                    echo v22.12.0";

/// ... and in the environment of a program that inherits this one's: `sync` asks `git` for the
/// source's commit and hands it no environment of its own.
#[test]
fn a_name_of_the_dotenv_reaches_a_child() {
    let (install, home) = (Install::new(), Home::new());
    fs::write(home.at(".strada/.env"), "STRADA_PROBE=from-the-dotenv\n").unwrap();
    home.program("git", "env > \"$HOME/git.env\"");
    let core = home.at("core");
    fs::create_dir_all(&core).unwrap();
    let (_, out, err) = home.run(
        &install,
        Some("rust"),
        &["sync", "--core-path", &core, "--dry-run"],
    );
    let seen = fs::read_to_string(home.at("git.env")).unwrap_or_default();
    assert!(
        seen.contains("STRADA_PROBE=from-the-dotenv\n"),
        "{seen}{out}{err}"
    );
}

/// The launcher names the Node it runs on before the `.env` is loaded, over what was there, so a
/// `.env` cannot name another.
#[test]
fn the_dotenv_does_not_choose_the_node() {
    let (said, seen) = doctor_with("STRADA_NODE_PATH=/no/such/node\n");
    if cfg!(windows) {
        // No `npm` of `.env`'s run notes anything there: the version the report names is the
        // launching Node's.
        assert!(said.contains("Detected Node.js 22.12.0."), "{said}");
        return;
    }
    assert!(
        seen.contains("STRADA_NODE_PATH=/the/real/node\n"),
        "{seen}{said}"
    );
}

/// `process.versions.node` is of a Node that started before the `.env` was loaded.
#[test]
fn the_dotenv_does_not_reach_the_node_that_says_its_version() {
    let (install, home) = (Install::new(), Home::new());
    fs::write(home.at(".strada/.env"), "NODE_OPTIONS=--no-such-option\n").unwrap();
    let mut node = home.at("bin/node");
    // `sh` takes a `\` of the script for an escape.
    if cfg!(windows) {
        node = node.replace('\\', "/");
    }
    home.program("node", &NODE.replace("/the/real/node", &node));
    let (_, out, err) = home.run(&install, Some("rust"), &["doctor"]);
    assert!(out.contains("Detected Node.js 22.12.0."), "{out}{err}");
}

/// ... and in the Node helper's, where a skill of the user's is imported by a start. The helper is
/// handed `process.env` with each import, and is started with it too, which Linux lets the skill
/// read back.
#[test]
fn a_name_of_the_dotenv_reaches_the_node_helper() {
    let (install, home) = (Install::new(), Home::new());
    let (web, dashboard) = (free_port(), free_port());
    bootable(&install, &home, web, dashboard);
    let mut dotenv = fs::OpenOptions::new()
        .append(true)
        .open(format!("{}/.env", install.root))
        .unwrap();
    writeln!(dotenv, "STRADA_PROBE=from-the-dotenv").unwrap();
    let skill = home.at(".strada/skills/probe-skill");
    fs::create_dir_all(&skill).unwrap();
    fs::write(
        format!("{skill}/SKILL.md"),
        "---\nname: probe-skill\nversion: 1.0.0\ndescription: An invented skill\n---\nBody.\n",
    )
    .unwrap();
    fs::write(
        format!("{skill}/index.js"),
        "import { readFileSync, writeFileSync } from 'node:fs';\n\
         let started = [];\n\
         try { started = readFileSync('/proc/self/environ', 'utf8').split('\\0'); } catch {}\n\
         const at = started.find((entry) => entry.startsWith('STRADA_PROBE='));\n\
         writeFileSync(process.env.PROBE_FILE,\n\
           `now=${process.env.STRADA_PROBE}\\nstarted=${at?.slice(13)}\\nend\\n`);\n\
         export default [];\n",
    )
    .unwrap();
    let mut command = home.command(&install, Some("rust"), &["start", "--channel", "web"]);
    command
        .env("STRADA_SOURCE_CHECKOUT", "true")
        .env("STRADA_NODE_PATH", which("node"))
        .env("PROBE_FILE", home.at("helper.probe"))
        .env("HTTPS_PROXY", "http://127.0.0.1:9")
        .env("HTTP_PROXY", "http://127.0.0.1:9")
        .env("NO_PROXY", "127.0.0.1,localhost")
        .stdout(fs::File::create(home.at("start.out")).unwrap())
        .stderr(Stdio::null());
    let mut app = command.spawn().unwrap();
    let probe = || fs::read_to_string(home.at("helper.probe")).unwrap_or_default();
    let started = Instant::now();
    while !probe().ends_with("end\n")
        && app.try_wait().unwrap().is_none()
        && started.elapsed() < Duration::from_secs(60)
    {
        std::thread::sleep(Duration::from_millis(100));
    }
    let seen = probe();
    let _ = app.kill();
    let _ = app.wait();
    let said = fs::read_to_string(home.at("start.out")).unwrap_or_default();
    assert!(seen.contains("now=from-the-dotenv\n"), "{seen}{said}");
    if cfg!(target_os = "linux") {
        assert!(seen.contains("started=from-the-dotenv\n"), "{seen}{said}");
    }
}

/// The first `name` on the test's own `PATH`.
fn which(name: &str) -> std::path::PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX)))
        .find(|file| file.is_file())
        .unwrap()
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
    // The original detects no runtimes on Windows, and says so.
    if cfg!(windows) {
        assert!(
            err.contains("Runtime detection is not supported on Windows."),
            "{err}"
        );
    } else {
        assert!(out.contains("Install root:"), "{out}");
        assert!(out.contains("Version: v"), "{out}");
    }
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
            "node {} --wrapper-kind posix --wrapper-path {} {}\n",
            sb_js::path::join(&[&install.root, "scripts/source-launcher.mjs"]),
            sb_js::path::join(&[&install.root, "strada"]),
            args.join(" ")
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
                "node {} uninstall-command --purge-config --force\n",
                sb_js::path::join(&[&install.root, "scripts/source-launcher.mjs"])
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
#[cfg(unix)]
fn wait_for(what: &str, mut reached: impl FnMut() -> bool) {
    let started = Instant::now();
    while !reached() {
        assert!(started.elapsed() < Duration::from_secs(90), "{what}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// The whole program: `supervise` starts a runtime, and `kill` stops both, so that nothing
/// restarts it. Nothing leaves the machine: the proxy the environment names takes no calls.
// `strada kill` is not available on Windows.
#[cfg(unix)]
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
