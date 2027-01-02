//! W12-MAC1: `strada setup`, the launcher's menu and the terminal channel at a terminal, driven
//! by its keys, beside what the original writes to the same terminal: every byte, the exit, the
//! `.env` and the programs started.
//!
//! This binary is the driver and, with `SB_TTY_CHILD` set, the port's wizard process. With
//! `SB_TTY_RECORD=<file>` it drives the original instead (`runner.ts`, and `preload.mjs` of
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
    if std::env::var_os("SB_TTY_SHELL").is_some() {
        unix::shell()
    } else if std::env::var_os("SB_TTY_CHILD").is_some() {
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
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::path::{Path, PathBuf};
    use std::process::{Command, ExitCode, Stdio};
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use sb_app::core::launcher::{LauncherAction, LauncherMenuContext, prompt_launcher_action};
    use sb_app::core::terminal_wizard::{
        SetupMethod, SystemTerminal, TerminalWizardDeps, run_terminal_wizard,
    };
    use sb_app::index::launcher::LinePrompt;
    use sb_channels::channels::cli::repl::{CliChannel, ProcessSignals};
    use sb_channels::channels::cli::stdio::StdTerminal;
    use sb_contracts::channels::channel_core_interface::{
        ConfirmationRequest, IChannelCore, IChannelInteractive, IChannelReceiver, IChannelSender,
    };
    use sb_js::JsString;
    use sb_js::json::{self, Value};
    use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
    use sb_replay::{TempDir, object};
    use sb_rt::Task;

    const PATIENCE: Duration = Duration::from_secs(60);
    const REPOSITORY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../..");

    /// What to wait for on the terminal, and the keys then typed. A wait that begins with
    /// `<commands>` is for the log of started programs. In place of keys: `<SIZE n>` gives the
    /// terminal n columns, `<GO>` lets the answer to `later` go, `<TERM>` is a `kill`.
    type Step = (&'static str, &'static str);

    #[derive(Default)]
    struct Case {
        name: &'static str,
        /// `--web`, `--terminal`, or empty for the menu of the setup; `menu` is the launcher's
        /// menu and `chat` the terminal channel.
        mode: &'static str,
        built: bool,
        steps: &'static [Step],
        /// Standard input is a pipe that holds this, and the output stays a terminal.
        piped: Option<&'static str>,
        /// A shell that continues its job whenever it stops runs the process.
        job: bool,
        /// `TERM`, in the place of `xterm`.
        term: Option<&'static str>,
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
                ..Case::default()
            },
            Case {
                name: "every answer edited before it is sent",
                mode: "terminal",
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
                ..Case::default()
            },
            Case {
                name: "Ctrl+C at a question with text",
                mode: "terminal",
                steps: &[(PATH, "<DIR>/Ga\x03")],
                ..Case::default()
            },
            Case {
                name: "Ctrl+D on an empty line",
                mode: "terminal",
                steps: &[(PATH, "a\x7f\x04")],
                ..Case::default()
            },
            Case {
                name: "Ctrl+D on the text of a line, then the menu's answer",
                mode: "",
                steps: &[(METHOD, "12\x01\x04\x05\x04\r"), (PATH, "\x04")],
                ..Case::default()
            },
            Case {
                name: "enter as a line feed and a refused answer",
                mode: "terminal",
                steps: &[(PATH, "/no/such\n"), ("Please try again.", "\x03")],
                ..Case::default()
            },
            Case {
                name: "the web method, then Ctrl+C while it waits",
                mode: "web",
                built: true,
                steps: &[
                    ("<commands>open", ""),
                    ("didn't open automatically)", "\x03"),
                ],
                ..Case::default()
            },
            Case {
                name: "the launcher's menu, edited",
                mode: "menu",
                steps: &[
                    ("(default: 1): ", "9\x7f8\x1b[D2\r"),
                    ("listed options.", ""),
                    ("(default: 1): ", "\x1b[A\x15\x0c9\r"),
                    ("(default: 1): ", "\x03"),
                ],
                ..Case::default()
            },
            Case {
                name: "the launcher's menu, then the chat reads every key",
                mode: "menu",
                steps: &[
                    ("(default: 1): ", "2\r"),
                    ("you> ", "h"),
                    ("h", "i\r"),
                    ("heard hi", "\x03"),
                ],
                ..Case::default()
            },
            Case {
                name: "the chat: history, an answer while a line is typed, Ctrl+C",
                mode: "chat",
                steps: &[
                    ("you> ", "first one\r"),
                    ("heard first one", ""),
                    ("you> ", "later\r"),
                    ("later", ""),
                    ("you> ", "half a li"),
                    ("half a li", "<GO>"),
                    ("heard later", ""),
                    // The prompt is drawn again with the cursor at its start.
                    ("half a li\x1b[6G", "my \x1b[F\x7f\x7f\x7f\r"),
                    ("heard my half a", ""),
                    ("you> ", "\x1b[A\x1b[A\x1b[A\r"),
                    ("heard first one", ""),
                    ("you> ", "ask\r"),
                    ("Choice: ", "x\x7f2\r"),
                    ("heard green", ""),
                    ("you> ", "not sent\x03 nor this\r"),
                ],
                ..Case::default()
            },
            Case {
                name: "the chat: Ctrl+C while it works",
                mode: "chat",
                steps: &[
                    ("you> ", "later\r"),
                    ("later", "\x03"),
                    ("before shutting down...", "<GO>"),
                ],
                ..Case::default()
            },
            Case {
                name: "the chat: what follows exit in the same paste",
                mode: "chat",
                steps: &[("you> ", "exit\rand more\r")],
                ..Case::default()
            },
            Case {
                name: "the chat: Ctrl+D",
                mode: "chat",
                steps: &[("you> ", "\x04")],
                ..Case::default()
            },
            Case {
                name: "the chat: stopped, continued, and deaf until the next prompt",
                mode: "chat",
                job: true,
                steps: &[
                    ("you> ", "later\r"),
                    ("you> \x1b[6G", "ab\x1acd"),
                    ("abcd\x1b[10G", "ef\r"),
                    ("", "<GO>"),
                    ("heard efabcd", "\x04"),
                ],
                ..Case::default()
            },
            Case {
                name: "a question, stopped and continued",
                mode: "terminal",
                job: true,
                steps: &[(PATH, "ab\x1a")],
                ..Case::default()
            },
            Case {
                name: "the terminal gets narrower and wider",
                mode: "terminal",
                steps: &[
                    (PATH, "0123456789"),
                    ("0123456789", "<SIZE 20>"),
                    ("0123456789", "\x1b[D\x1b[D\x1b[D"),
                    ("\x1b[1D\x1b[1D\x1b[1D", "<SIZE 90>"),
                    ("0123456789", "x\x03"),
                ],
                ..Case::default()
            },
            Case {
                name: "a kill while the terminal is raw",
                mode: "terminal",
                steps: &[(PATH, "ab"), ("ab", "<TERM>")],
                ..Case::default()
            },
            Case {
                name: "the setup without cursor movement",
                mode: "terminal",
                term: Some("dumb"),
                steps: &[(PATH, "/no/such\x1b[D\x7f\r"), ("again.", "x\x03")],
                ..Case::default()
            },
            Case {
                name: "the chat without cursor movement",
                mode: "chat",
                term: Some("dumb"),
                steps: &[
                    ("you> ", "a\x01b\x7f\x1b[Dc\r"),
                    ("heard ", ""),
                    ("you> ", "d\x04"),
                ],
                ..Case::default()
            },
            Case {
                name: "the chat with piped input",
                mode: "chat",
                piped: Some("one\r\ntwo\x1b[D\x1b[D_\nthr\x7fee"),
                ..Case::default()
            },
            Case {
                name: "the setup with piped input",
                mode: "terminal",
                piped: Some("/no/such\n/no/other"),
                ..Case::default()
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

    struct Signals(CliSlot);

    type CliSlot = Rc<std::cell::RefCell<Option<CliChannel>>>;

    impl ProcessSignals for Signals {
        fn sigint_listener_count(&self) -> usize {
            1
        }

        fn emit_sigint(&self) {
            println!("<SIGINT>");
            let channel = self.0.borrow().clone().unwrap();
            let _ = sb_rt::start(async move {
                channel.disconnect().await.unwrap();
                std::process::exit(0)
            });
        }

        fn kill_self_with_sigint(&self) {}
    }

    /// `chat()` of `runner.ts`.
    async fn chat() {
        let slot = CliSlot::default();
        let channel = CliChannel::new(Rc::new(StdTerminal), Rc::new(Signals(slot.clone())));
        *slot.borrow_mut() = Some(channel.clone());
        let answering = channel.clone();
        channel.on_message(Rc::new(move |message| {
            let channel = answering.clone();
            Box::pin(async move {
                let mut text = message.text;
                let said = text.to_string_lossy();
                if said == "later" {
                    let go = Path::new(&std::env::var_os("HOME").unwrap()).join("go");
                    while !go.exists() {
                        sb_rt::sleep(5.0).await;
                    }
                }
                if said == "ask" {
                    let question = ConfirmationRequest {
                        chat_id: "cli-local".to_owned(),
                        user_id: None,
                        question: "Which?".into(),
                        options: vec!["red".into(), "green".into()],
                        details: None,
                    };
                    text = channel.request_confirmation(question).await?;
                }
                let mut answer = JsString::from("heard ");
                answer.push(&text);
                channel.send_text("cli-local", &answer).await
            })
        }));
        channel.connect().await.unwrap();
        Task::<()>::pending().await;
    }

    /// `menu()` of `runner.ts`.
    async fn menu() {
        let terminal = Rc::new(SystemTerminal);
        let prompt = LinePrompt::new(terminal, true, Rc::new(|| std::process::exit(0)));
        let context = LauncherMenuContext {
            default_channel: "web".to_owned(),
            web_port: 3000.0,
            dashboard_port: 3100.0,
        };
        let action = prompt_launcher_action(&context, Rc::new(prompt))
            .await
            .unwrap();
        match action {
            LauncherAction::Start { channel_type, .. } => {
                println!("<start {channel_type}>");
                if channel_type == "cli" {
                    chat().await;
                }
            }
            LauncherAction::Setup => println!("<setup >"),
            LauncherAction::Doctor => println!("<doctor >"),
            LauncherAction::Exit => println!("<exit >"),
        }
    }

    /// What a shell does for its job: the terminal is the job's, and a job that stops is
    /// continued at once.
    pub fn shell() -> ExitCode {
        let mut words = std::env::args_os().skip(1);
        let mut command = Command::new(words.next().unwrap());
        command.args(words).env_remove("SB_TTY_SHELL");
        // SAFETY: async-signal-safe calls in the new process; the signal is blocked since the
        // job is in the background until the terminal is its own.
        #[allow(unsafe_code)]
        let job = unsafe {
            command.pre_exec(|| {
                let mut stop: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&raw mut stop);
                libc::sigaddset(&raw mut stop, libc::SIGTTOU);
                libc::setpgid(0, 0);
                libc::sigprocmask(libc::SIG_BLOCK, &raw const stop, std::ptr::null_mut());
                let given = libc::tcsetpgrp(0, libc::getpid());
                libc::sigprocmask(libc::SIG_UNBLOCK, &raw const stop, std::ptr::null_mut());
                if given < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
            command.spawn().unwrap().id().cast_signed()
        };
        loop {
            let mut status = 0;
            // SAFETY: waits for the child of this process and signals it.
            #[allow(unsafe_code)]
            unsafe {
                assert_eq!(libc::waitpid(job, &raw mut status, libc::WUNTRACED), job);
                if libc::WIFSTOPPED(status) {
                    println!("<stopped>");
                    libc::kill(job, libc::SIGCONT);
                    continue;
                }
            }
            return ExitCode::from(u8::try_from(libc::WEXITSTATUS(status)).unwrap());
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
            match env["SB_MODE"].as_str() {
                "chat" => chat().await,
                "menu" => menu().await,
                _ => {}
            }
            if matches!(env["SB_MODE"].as_str(), "chat" | "menu") {
                return 0;
            }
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
                repository.join("rust/fixtures/sb-app/W12-MAC1/runner.ts"),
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

    /// Written by the driver once the process has left, so that the reader knows its end: macOS
    /// throws away what was not read when the last descriptor of the other end closes, so one
    /// stays open.
    const END: &[u8] = b"\0end of the process\0";

    /// Everything the terminal is written, kept as it comes.
    fn collect(mut from: fs::File) -> (Arc<Mutex<Vec<u8>>>, std::thread::JoinHandle<()>) {
        let into = Arc::new(Mutex::new(Vec::new()));
        let filled = into.clone();
        let reader = std::thread::spawn(move || {
            let mut chunk = [0_u8; 4096];
            while let Ok(read @ 1..) = from.read(&mut chunk) {
                let mut all = filled.lock().unwrap();
                all.extend_from_slice(&chunk[..read]);
                if all.ends_with(END) {
                    let end = all.len() - END.len();
                    all.truncate(end);
                    break;
                }
            }
        });
        (into, reader)
    }

    /// What the modes of a terminal say about its input, output and echo.
    fn modes(terminal: &fs::File) -> [libc::tcflag_t; 3] {
        // SAFETY: an all zero `termios` is a valid value, which tcgetattr overwrites.
        #[allow(unsafe_code)]
        unsafe {
            let mut now: libc::termios = std::mem::zeroed();
            assert_eq!(libc::tcgetattr(terminal.as_raw_fd(), &raw mut now), 0);
            // macOS adds `PENDIN` by itself when lines are read again.
            let echo = libc::ECHO | libc::ICANON | libc::ISIG | libc::IEXTEN;
            [now.c_iflag, now.c_oflag, now.c_lflag & echo]
        }
    }

    fn resize(master: &fs::File, columns: u16) {
        let size = libc::winsize {
            ws_row: 24,
            ws_col: columns,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: the request reads one `winsize`.
        #[allow(unsafe_code)]
        let set = unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ, &raw const size) };
        assert_eq!(set, 0);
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
        if case.job {
            let job = command;
            command = Command::new(std::env::current_exe().unwrap());
            command.arg(job.get_program()).args(job.get_args());
        }
        let path = format!("{}:/usr/bin:/bin", place.bin.display());
        command
            .env_clear()
            .env("PATH", path)
            .env("HOME", &home)
            .env("STRADA_HOME", &strada)
            .env("STRADA_SOURCE_CHECKOUT", "false")
            .env("STRADA_INSTALL_ROOT", &place.install)
            .env("SETUP_WIZARD_PORT", port.to_string())
            .env("TERM", case.term.unwrap_or("xterm"))
            .env("TZ", "UTC")
            .env("SB_COMMANDS", &commands)
            .env("SB_REQUESTS", dir.join("requests.log"))
            .env("SB_MODE", case.mode)
            .current_dir(&home);
        if case.job {
            command.env("SB_TTY_SHELL", "1");
        }
        if !original {
            command.env("SB_TTY_CHILD", "1");
        }

        let (mut child, mut master, held, before) = {
            let _alone = super::common::spawning();
            let super::common::Pty { master, slave } = super::common::pty(80);
            let held = slave.try_clone().unwrap();
            // Asked of the master: macOS takes the terminal from `held` when its session ends.
            let before = modes(&master);
            command
                .stdin(if case.piped.is_some() {
                    Stdio::piped()
                } else {
                    Stdio::from(slave.try_clone().unwrap())
                })
                .stdout(slave.try_clone().unwrap())
                .stderr(Stdio::from(slave));
            // SAFETY: both calls are async-signal-safe; descriptor 1 is the terminal by then.
            // The request is an `unsigned int` on macOS.
            #[allow(unsafe_code, clippy::useless_conversion)]
            unsafe {
                command.pre_exec(|| {
                    if libc::setsid() < 0 || libc::ioctl(1, libc::TIOCSCTTY.into(), 0) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            let child = command.spawn().unwrap();
            drop(command);
            (child, master, held, before)
        };
        if let Some(text) = case.piped {
            let mut input = child.stdin.take().unwrap();
            input.write_all(text.as_bytes()).unwrap();
        }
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
            if *keys == "<GO>" {
                fs::write(home.join("go"), "").unwrap();
            } else if *keys == "<TERM>" {
                // SAFETY: signals the child, which has not been waited for.
                #[allow(unsafe_code)]
                unsafe {
                    libc::kill(child.id().cast_signed(), libc::SIGTERM);
                }
            } else if let Some(columns) = keys.strip_prefix("<SIZE ") {
                resize(&master, columns.trim_end_matches('>').parse().unwrap());
            } else {
                let keys = keys.replace("<DIR>", dir.to_str().unwrap());
                master.write_all(keys.as_bytes()).unwrap();
            }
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
        let left = if modes(&master) == before {
            "as it was"
        } else {
            "changed"
        };
        // Where `held` is gone the reader ends by itself.
        let _ = (&held).write_all(END);
        let deadline = Instant::now() + PATIENCE;
        while !reader.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(reader.is_finished(), "{name}: the terminal did not end");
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
        let started = fs::read_to_string(&commands).unwrap_or_default();
        let _ = fs::remove_dir_all(&dir);
        let string = |text: String| Value::String(text.as_str().into());
        Ok(object([
            ("screen", string(mask(&printed()))),
            ("end", string(end)),
            ("terminal", string(left.to_owned())),
            ("dotenv", string(mask(&dotenv))),
            ("commands", string(mask(&started))),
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
            for key in ["screen", "end", "terminal", "dotenv", "commands", "files"] {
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
