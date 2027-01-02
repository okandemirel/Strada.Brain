//! W12-MAC1: `strada setup` at a terminal, driven by its keys, beside what the original writes to
//! the same terminal: every byte, the exit, the `.env` and the programs started.
//!
//! This binary is the driver and, with `SB_TTY_CHILD` set, the port's wizard process. With
//! `SB_TTY_RECORD=<file>` it drives the original instead (`runner.ts` and `preload.mjs` of
//! W10-SET2, Node 26.15.0) and writes what it did. `record.mjs` is not used: the web method
//! listens on a port, which it forbids. The recording of macOS, whose browser program is
//! `open`, is `tty.macos.json`.

#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::string_slice)]

#[cfg(not(unix))]
fn main() {}

#[cfg(unix)]
mod common;

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    if std::env::var_os("SB_TTY_CHILD").is_some() {
        unix::wizard_process()
    } else {
        unix::drive()
    }
}

#[cfg(unix)]
mod unix {
    use std::fs;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::path::{Path, PathBuf};
    use std::process::{Command, ExitCode, Stdio};
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use sb_app::core::terminal_wizard::{SetupMethod, TerminalWizardDeps, run_terminal_wizard};
    use sb_js::json::{self, Value};
    use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
    use sb_replay::{TempDir, object};
    use sb_rt::Task;

    const PATIENCE: Duration = Duration::from_secs(60);
    const REPOSITORY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../..");

    /// What to wait for on the terminal, and the keys then typed. A wait that begins with
    /// `<commands>` is for the log of started programs.
    type Step = (&'static str, &'static str);

    struct Case {
        name: &'static str,
        /// `--web`, `--terminal`, or empty for the menu.
        mode: &'static str,
        built: bool,
        steps: &'static [Step],
    }

    const METHOD: &str = "Choose [1/2] (default: 1): ";
    const PATH: &str = "? Unity project path: ";
    const MCP: &str = "Install Strada.MCP now? [Y/n]: ";
    const PROVIDER: &str = "[default: claude]: ";
    const ANOTHER: &str = "orchestration? [y/N]: ";
    const AUTH: &str = "[default: api-key]: ";
    const KEY: &str = "? Claude API key: ";
    const EMBEDDING: &str = "? Embedding provider (";
    const CHANNEL: &str = "? Default channel (";
    const LANGUAGE: &str = "? Language (";

    fn cases() -> Vec<Case> {
        vec![
            Case {
                name: "answers typed as they are",
                mode: "terminal",
                built: false,
                steps: &[
                    (PATH, "<DIR>/Game\r"),
                    (MCP, "n\r"),
                    (PROVIDER, "\r"),
                    (ANOTHER, "\r"),
                    (AUTH, "\r"),
                    (KEY, "sk-ant-invented-000\r"),
                    (EMBEDDING, "\r"),
                    (CHANNEL, "\r"),
                    (LANGUAGE, "\r"),
                ],
            },
            Case {
                name: "every answer edited before it is sent",
                mode: "terminal",
                built: false,
                steps: &[
                    // Left twice and a letter between; Ctrl+E; Ctrl+B, Ctrl+F, Right at the end.
                    (PATH, "<DIR>/Gme\x1b[D\x1b[Da\x05\x02\x06\x1b[C\r"),
                    // Backspace, and Ctrl+H.
                    (MCP, "y\x7fq\x08n\r"),
                    // Ctrl+A, the Delete key, End; Ctrl+D with text to its right.
                    (PROVIDER, "xyclaude\x01\x1b[3~\x04\x1b[F\r"),
                    // A line over three rows under an 80 column prompt; Home, Down, Ctrl+K.
                    (
                        ANOTHER,
                        "0123456789012345678901234567890123456789012345678901234567890123456789\
                         01234567890123456789012345678901234567890123456789012345678901234567890\
                         123456789\x1b[D\x1b[H\x1b[C\x1b[C\x0b\x15\r",
                    ),
                    // Ctrl+W twice, and Ctrl+D behind text, which does nothing.
                    (AUTH, "abc, def\x04\x17\x17\x17\r"),
                    // Ctrl+U, Ctrl+Y, Alt+Y.
                    (KEY, "sk-ant-\x15\x19invented-000\x1by\r"),
                    // Up into the history and Ctrl+U.
                    (EMBEDDING, "\x1b[A\x1b[A\x1b[B\x15\r"),
                    // Up for what begins as typed, Ctrl+P, Ctrl+N, Down past the newest.
                    (CHANNEL, "sk\x1b[A\x1b[B\x10\x0e\x0e\x1bOA\x1bOB\x15web\r"),
                    // Words by Alt and Ctrl, undo, redo, Tab, a wide character, Escape, Ctrl+L.
                    (
                        LANGUAGE,
                        "en, tr\x1bb\x1bf\x1b[1;5D\x1b[1;5C\x1bd\x1b\x7f\x17\x1f\x1e\x15\
                         é中😀\x7f\x7f\x7f\t\x7f\x0cen\r",
                    ),
                ],
            },
            Case {
                name: "Ctrl+C at a question with text",
                mode: "terminal",
                built: false,
                steps: &[(PATH, "<DIR>/Ga\x03")],
            },
            Case {
                name: "Ctrl+D on an empty line",
                mode: "terminal",
                built: false,
                steps: &[(PATH, "a\x7f\x04")],
            },
            Case {
                name: "Ctrl+D on the text of a line, then the menu's answer",
                mode: "",
                built: false,
                steps: &[(METHOD, "12\x01\x04\x05\x04\r"), (PATH, "\x04")],
            },
            Case {
                name: "enter as a line feed and a refused answer",
                mode: "terminal",
                built: false,
                steps: &[(PATH, "/no/such\n"), ("Please try again.", "\x03")],
            },
            Case {
                name: "the web method, then Ctrl+C while it waits",
                mode: "web",
                built: true,
                steps: &[
                    ("<commands>open", ""),
                    ("didn't open automatically)", "\x03"),
                ],
            },
        ]
    }

    // The port's process: the real terminal, the providers answered here.

    fn settled<T: Clone + 'static>(value: T) -> Task<T> {
        let task = Task::pending();
        task.settle(value);
        task
    }

    /// A body of one chunk.
    struct Once(std::cell::RefCell<Option<Vec<u8>>>);

    impl BodyStream for Once {
        fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
            settled(Ok(self.0.borrow_mut().take()))
        }

        fn cancel(&self) -> Task<Result<(), Thrown>> {
            self.0.borrow_mut().take();
            settled(Ok(()))
        }
    }

    struct Providers;

    impl Fetch for Providers {
        fn fetch(&self, url: &str, _: RequestInit) -> Task<Result<Response, Thrown>> {
            // The wizard's own requests to its setup server are not provider calls.
            assert!(!url.starts_with("http://127.0.0.1:"), "{url}");
            let body = r#"{"data":[{"id":"kimi-for-coding"}],"models":[{"name":"llama3"}]}"#;
            let body = Rc::new(Once(std::cell::RefCell::new(Some(body.into()))));
            settled(Ok(Response::new(200.0, Headers::new(), Some(body))))
        }
    }

    pub fn wizard_process() -> ExitCode {
        let env: sb_log::runtime_paths::Env = std::env::vars().collect();
        let mode = match std::env::var("SB_MODE").as_deref() {
            Ok("web") => Some(SetupMethod::Web),
            Ok("terminal") => Some(SetupMethod::Terminal),
            _ => None,
        };
        let install = env["STRADA_INSTALL_ROOT"].clone();
        let code = sb_rt::run(async move {
            let mut deps = TerminalWizardDeps::process(env, format!("{install}/src/core"));
            deps.wizard.use_providers(Rc::new(Providers));
            match run_terminal_wizard(mode, &deps).await {
                Ok(Some(wizard)) => {
                    println!("<a web wizard came back>");
                    wizard.shutdown().await;
                    0
                }
                Ok(None) => 0,
                Err(error) => {
                    eprintln!("<threw> {error}");
                    2
                }
            }
        })
        .unwrap();
        // `process.exit`, so that what is registered for the end of the process runs.
        std::process::exit(code)
    }

    // The driver.

    fn write(path: &Path, text: &str, mode: u32) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    fn copy(from: &Path, to: &Path) {
        if from.is_dir() {
            fs::create_dir_all(to).unwrap();
            for entry in fs::read_dir(from).unwrap() {
                let entry = entry.unwrap();
                copy(&entry.path(), &to.join(entry.file_name()));
            }
        } else {
            fs::copy(from, to).unwrap();
        }
    }

    fn fake_programs(bin: &Path) {
        let logged = "#!/bin/sh\necho \"$(basename \"$0\") $*\" >> \"$SB_COMMANDS\"\n";
        for name in ["npm", "git", "open", "xdg-open"] {
            write(&bin.join(name), logged, 0o755);
        }
        for name in ["claude", "codex", "which"] {
            write(&bin.join(name), "#!/bin/sh\nexit 1\n", 0o755);
        }
    }

    fn tree(dir: &Path, under: &str, out: &mut Vec<String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut names: Vec<String> = entries
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        for name in names {
            let path = dir.join(&name);
            if path.is_dir() {
                tree(&path, &format!("{under}{name}/"), out);
            } else {
                out.push(format!("{under}{name}"));
            }
        }
    }

    /// The `t` of the setup address and the time of the `.env` header.
    fn mask_times(text: &str) -> String {
        let mut out = String::new();
        let mut rest = text;
        loop {
            let found = ["?t=", "&t=", "^t=", "Generated by strada setup on "]
                .iter()
                .filter_map(|mark| rest.find(mark).map(|at| (at, *mark)))
                .min();
            let Some((at, mark)) = found else {
                return out + rest;
            };
            out.push_str(&rest[..at + mark.len()]);
            rest = &rest[at + mark.len()..];
            let end = if mark.ends_with('=') {
                rest.find(|c: char| !c.is_ascii_digit())
            } else {
                rest.find(char::is_whitespace)
            };
            let end = end.unwrap_or(rest.len());
            if end > 0 {
                out.push_str("<T>");
            }
            rest = &rest[end..];
        }
    }

    struct Place {
        _temp: TempDir,
        install: PathBuf,
        bin: PathBuf,
    }

    fn place(original: bool) -> Place {
        let temp = TempDir::new().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        let install = root.join("install");
        let bin = root.join("bin");
        fake_programs(&bin);
        write(
            &install.join("package.json"),
            "{\"name\":\"strada-brain\",\"type\":\"module\"}\n",
            0o644,
        );
        if original {
            let repository = fs::canonicalize(REPOSITORY).unwrap();
            copy(&repository.join("src"), &install.join("src"));
            let _ = fs::remove_dir_all(install.join("src/channels/web/static"));
            fs::copy(
                repository.join("rust/fixtures/sb-app/W10-SET2/runner.ts"),
                install.join("runner.ts"),
            )
            .unwrap();
            std::os::unix::fs::symlink(
                repository.join("node_modules"),
                install.join("node_modules"),
            )
            .unwrap();
        } else {
            fs::create_dir_all(install.join("src/core")).unwrap();
        }
        Place {
            _temp: temp,
            install,
            bin,
        }
    }

    fn port_free() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    }

    /// Everything the terminal is written, kept as it comes.
    fn collect(mut from: fs::File) -> (Arc<Mutex<Vec<u8>>>, std::thread::JoinHandle<()>) {
        let into = Arc::new(Mutex::new(Vec::new()));
        let filled = into.clone();
        let reader = std::thread::spawn(move || {
            let mut chunk = [0_u8; 4096];
            while let Ok(read @ 1..) = from.read(&mut chunk) {
                filled.lock().unwrap().extend_from_slice(&chunk[..read]);
            }
        });
        (into, reader)
    }

    fn run_case(case: &Case, place: &Place, original: bool) -> Result<Value, String> {
        let name = case.name;
        // The path is typed, and where the terminal's rows break depends on how long it is:
        // the same length on every system.
        let dir = PathBuf::from(format!("/tmp/w12t-{:010}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(place.install.join("web-portal"));
        let home = dir.join("home");
        let strada = home.join(".strada");
        fs::create_dir_all(&strada).unwrap();
        write(
            &dir.join("Game/ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.1f1\n",
            0o644,
        );
        write(
            &dir.join("Game/Packages/manifest.json"),
            "{\"dependencies\":{}}\n",
            0o644,
        );
        write(&dir.join("Game/Assets/.keep"), "", 0o644);
        if case.built {
            let dist = place.install.join("web-portal/dist");
            write(
                &dist.join("index.html"),
                "<html><head></head><body></body></html>\n",
                0o644,
            );
            write(&dist.join("assets/app.js"), "", 0o644);
        }
        let commands = dir.join("commands.log");
        let port = port_free();

        let mut command = if original {
            let repository = fs::canonicalize(REPOSITORY).unwrap();
            let url = |path: PathBuf| format!("file://{}", path.display());
            // The recorded process has a `PATH` of the fake programs and the system's.
            let node = std::env::split_paths(&std::env::var_os("PATH").unwrap())
                .map(|dir| dir.join("node"))
                .find(|node| node.is_file())
                .unwrap();
            let mut command = Command::new(node);
            command
                .arg("--no-deprecation")
                .arg("--import")
                .arg(url(repository.join("node_modules/tsx/dist/loader.mjs")))
                .arg("--import")
                .arg(url(
                    repository.join("rust/fixtures/sb-app/W10-SET2/preload.mjs")
                ))
                .arg(place.install.join("runner.ts"));
            command
        } else {
            Command::new(std::env::current_exe().unwrap())
        };
        let path = format!("{}:/usr/bin:/bin", place.bin.display());
        command
            .env_clear()
            .env("PATH", path)
            .env("HOME", &home)
            .env("STRADA_HOME", &strada)
            .env("STRADA_SOURCE_CHECKOUT", "false")
            .env("STRADA_INSTALL_ROOT", &place.install)
            .env("SETUP_WIZARD_PORT", port.to_string())
            .env("TERM", "xterm")
            .env("TZ", "UTC")
            .env("SB_COMMANDS", &commands)
            .env("SB_REQUESTS", dir.join("requests.log"))
            .env("SB_MODE", case.mode)
            .current_dir(&home);
        if !original {
            command.env("SB_TTY_CHILD", "1");
        }

        let (mut child, mut master) = {
            let _alone = super::common::spawning();
            let super::common::Pty { master, slave } = super::common::pty(80);
            command
                .stdin(slave.try_clone().unwrap())
                .stdout(slave.try_clone().unwrap())
                .stderr(Stdio::from(slave));
            // SAFETY: both calls are async-signal-safe; descriptor 0 is the terminal by then.
            // The request is an `unsigned int` on macOS.
            #[allow(unsafe_code, clippy::useless_conversion)]
            unsafe {
                command.pre_exec(|| {
                    if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY.into(), 0) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            let child = command.spawn().unwrap();
            drop(command);
            (child, master)
        };
        let (screen, reader) = collect(master.try_clone().unwrap());
        let printed = || String::from_utf8_lossy(&screen.lock().unwrap()).into_owned();

        let mut seen = 0;
        let mut outcome = Ok(());
        for (wait, keys) in case.steps {
            let deadline = Instant::now() + PATIENCE;
            loop {
                let found = match wait.strip_prefix("<commands>") {
                    Some(needle) => fs::read_to_string(&commands)
                        .unwrap_or_default()
                        .contains(needle)
                        .then_some(seen),
                    None => printed()[seen..]
                        .find(wait)
                        .map(|at| seen + at + wait.len()),
                };
                if let Some(next) = found {
                    seen = next;
                    break;
                }
                if Instant::now() > deadline || child.try_wait().unwrap().is_some() {
                    outcome = Err(format!("no {wait:?}"));
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            if outcome.is_err() {
                break;
            }
            let keys = keys.replace("<DIR>", dir.to_str().unwrap());
            master.write_all(keys.as_bytes()).unwrap();
        }
        let deadline = Instant::now() + PATIENCE;
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break Some(status);
            }
            if Instant::now() > deadline || outcome.is_err() {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        reader.join().unwrap();
        outcome.map_err(|why| format!("{name}: {why}\n{:?}", printed()))?;
        let status = status.ok_or_else(|| format!("{name}: did not end\n{:?}", printed()))?;

        // `/tmp` is a link on macOS.
        let real = fs::canonicalize(&dir).unwrap();
        let mask = |text: &str| {
            mask_times(text)
                .replace(real.to_str().unwrap(), "<DIR>")
                .replace(dir.to_str().unwrap(), "<DIR>")
                .replace(place.install.to_str().unwrap(), "<INSTALL>")
                .replace(&port.to_string(), "<PORT>")
        };
        let end = match (status.code(), status.signal()) {
            (Some(code), _) => format!("exit {code}"),
            (None, signal) => format!("signal {}", signal.unwrap_or_default()),
        };
        let dotenv = fs::read_to_string(strada.join(".env")).unwrap_or_default();
        let mut files = Vec::new();
        tree(&strada, "", &mut files);
        let _ = fs::remove_dir_all(&dir);
        let string = |text: String| Value::String(text.as_str().into());
        Ok(object([
            ("screen", string(mask(&printed()))),
            ("end", string(end)),
            ("dotenv", string(mask(&dotenv))),
            (
                "commands",
                string(mask(&fs::read_to_string(&commands).unwrap_or_default())),
            ),
            ("files", string(files.join("\n"))),
        ]))
    }

    pub fn drive() -> ExitCode {
        let filter = std::env::args().skip(1).find(|a| !a.starts_with('-'));
        let record = std::env::var_os("SB_TTY_RECORD").map(PathBuf::from);
        let fixture = Path::new(REPOSITORY).join("rust/fixtures/sb-app/W12-MAC1/tty.json");
        let recorded = match record {
            Some(_) => Vec::new(),
            None => sb_replay::load_here(&fixture).unwrap(),
        };
        let place = place(record.is_some());
        let (mut run, mut failed, mut written) = (0, 0, Vec::new());
        for case in cases() {
            if filter
                .as_ref()
                .is_some_and(|f| !case.name.contains(f.as_str()))
            {
                continue;
            }
            run += 1;
            let actual = match run_case(&case, &place, record.is_some()) {
                Ok(actual) => actual,
                Err(why) => {
                    failed += 1;
                    println!("FAILED {why}");
                    continue;
                }
            };
            if record.is_some() {
                written.push(object([
                    ("name", Value::String(case.name.into())),
                    ("op", Value::String("tty".into())),
                    ("ok", actual),
                ]));
                continue;
            }
            let expected = recorded.iter().find(|c| c.name == case.name);
            let Some(sb_replay::Outcome::Ok(expected)) = expected.map(|c| &c.expect) else {
                failed += 1;
                println!("FAILED {}: not recorded", case.name);
                continue;
            };
            for key in ["screen", "end", "dotenv", "commands", "files"] {
                let text = |value: &Value| {
                    value
                        .get(key)
                        .and_then(Value::as_str)
                        .map(|s| s.to_string_lossy())
                };
                let (theirs, ours) = (text(expected), text(&actual));
                if theirs != ours {
                    failed += 1;
                    println!(
                        "FAILED {}: {key}\n--- recorded\n{theirs:?}\n--- ours\n{ours:?}",
                        case.name
                    );
                    break;
                }
            }
        }
        if let Some(record) = record {
            let all = object([("cases", Value::Array(written))]);
            fs::write(record, json::stringify_pretty(&all, " ").unwrap() + "\n").unwrap();
        }
        println!("w12_mac1_tty: {} passed, {failed} failed", run - failed);
        if failed == 0 && run > 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    }
}
