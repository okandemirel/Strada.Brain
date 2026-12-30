//! W10-SET2: the recorded `strada setup` runs, driven over a pipe as they were recorded. This
//! binary is both the driver and, with `SB_WIZARD_CHILD` set, the wizard process: the real
//! terminal, the real programs on `PATH` and `process.exit`, with the providers answered here.

#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::string_slice)]

#[cfg(not(unix))]
fn main() {}

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    if std::env::var_os("SB_WIZARD_CHILD").is_some() {
        unix::wizard_process()
    } else {
        unix::drive()
    }
}

#[cfg(unix)]
mod common;

#[cfg(unix)]
mod unix {
    use std::fs;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::path::{Path, PathBuf};
    use std::process::{Command, ExitCode, ExitStatus, Stdio};
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use sb_app::core::terminal_wizard::{SetupMethod, TerminalWizardDeps, run_terminal_wizard};
    use sb_js::json::{self, Value};
    use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
    use sb_replay::TempDir;
    use sb_rt::Task;

    const PATIENCE: Duration = Duration::from_secs(60);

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

    /// `preload.mjs`: the providers answer by the key they are sent.
    struct Providers {
        requests: String,
    }

    impl Providers {
        fn note(&self, line: &str) {
            let mut file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.requests)
                .unwrap();
            writeln!(file, "{line}").unwrap();
        }
    }

    impl Fetch for Providers {
        fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
            self.note(&format!(
                "{} {url}",
                init.method.as_deref().unwrap_or("GET")
            ));
            let sent: String = init
                .headers
                .iter()
                .map(|(_, v)| v.as_str())
                .chain([url])
                .collect();
            if sent.contains("hang") {
                self.note("hanging");
                return Task::pending();
            }
            let (status, body) = if sent.contains("refused") {
                (401.0, r#"{"error":{"message":"bad key"}}"#)
            } else {
                (
                    200.0,
                    r#"{"data":[{"id":"kimi-for-coding"}],"models":[{"name":"llama3"}]}"#,
                )
            };
            let body = Rc::new(Once(std::cell::RefCell::new(Some(body.into()))));
            let headers = Headers::new();
            settled(Ok(Response::new(status, headers, Some(body))))
        }
    }

    /// `runner.ts`.
    pub fn wizard_process() -> ExitCode {
        let env: sb_log::runtime_paths::Env = std::env::vars().collect();
        let install = env["STRADA_INSTALL_ROOT"].clone();
        let mode = match env.get("SB_MODE").map(String::as_str) {
            Some("terminal") => Some(SetupMethod::Terminal),
            Some("web") => Some(SetupMethod::Web),
            _ => None,
        };
        let requests = env["SB_REQUESTS"].clone();
        let code = sb_rt::run(async move {
            let mut deps = TerminalWizardDeps::process(env, format!("{install}/src/core"));
            // The platform of the recording, whose browser program is `xdg-open`.
            deps.wizard.platform = "linux".to_owned();
            deps.wizard.use_providers(Rc::new(Providers { requests }));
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
        ExitCode::from(code)
    }

    fn write(path: &Path, text: &str, mode: u32) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    fn fake_programs(bin: &Path) {
        let logged = |body: &str| {
            format!(
                "#!/bin/sh\necho \"$(basename \"$0\") $* [cwd $(pwd)]\" >> \"$SB_COMMANDS\"\n{body}\n"
            )
        };
        let build = "mkdir -p web-portal/dist/assets && echo \"<html><head></head><body></body></html>\" > web-portal/dist/index.html && : > web-portal/dist/assets/app.js";
        let npm = format!(
            "case \"$1 $2 $3\" in \"install --prefix web-portal\") exit \"${{SB_NPM_INSTALL:-0}}\";; \"--prefix web-portal run\") if [ -n \"$SB_NPM_BUILDS\" ]; then {build}; fi; exit \"${{SB_NPM_BUILD:-0}}\";; esac; exit 0"
        );
        let git = "case \"$*\" in *\"submodule add\"*) for last; do :; done; mkdir -p \"$last/unity-package/com.strada.mcp\"; echo '{\"name\":\"strada-mcp\",\"version\":\"9.8.7\"}' > \"$last/package.json\"; echo '{\"name\":\"com.strada.mcp\",\"version\":\"9.8.7\"}' > \"$last/unity-package/com.strada.mcp/package.json\";; esac; exit \"${SB_GIT:-0}\"";
        write(&bin.join("npm"), &logged(&npm), 0o755);
        write(&bin.join("xdg-open"), &logged("exit 0"), 0o755);
        write(&bin.join("git"), &logged(git), 0o755);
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

    fn until(what: &str, mut ready: impl FnMut() -> bool) -> Result<(), String> {
        let deadline = Instant::now() + PATIENCE;
        while !ready() {
            if Instant::now() > deadline {
                return Err(format!("waited too long for {what}"));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    fn collect(
        mut from: impl Read + Send + 'static,
    ) -> (Arc<Mutex<Vec<u8>>>, std::thread::JoinHandle<()>) {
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

    fn text(value: &Value) -> String {
        value.as_str().unwrap().to_string_lossy()
    }

    fn flag(case: &Value, key: &str) -> bool {
        case.get(key).and_then(Value::as_bool) == Some(true)
    }

    fn pairs(case: &Value, key: &str) -> Vec<(String, String)> {
        case.get(key)
            .and_then(Value::as_object)
            .into_iter()
            .flat_map(|o| o.iter().map(|(k, v)| (k.to_string_lossy(), text(v))))
            .collect()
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
            let (end, stand_in) = if mark.ends_with('=') {
                let end = rest.find(|c: char| !c.is_ascii_digit());
                (end.unwrap_or(rest.len()), "<T>")
            } else {
                let end = rest.find(char::is_whitespace);
                (end.unwrap_or(rest.len()), "<TS>")
            };
            if end > 0 {
                out.push_str(stand_in);
            }
            rest = &rest[end..];
        }
    }

    fn free_port() -> u16 {
        loop {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            // The case with a taken port moves on to the next one.
            if TcpListener::bind(("127.0.0.1", port + 1)).is_ok() {
                return port;
            }
        }
    }

    fn run_case(
        case: &Value,
        root: &Path,
        install: &Path,
        bin: &Path,
    ) -> Result<Vec<(&'static str, String)>, String> {
        let name = text(case.get("name").unwrap());
        let dir = root.join("case");
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(install.join("web-portal"));
        let home = dir.join("home");
        let strada = home.join(".strada");
        fs::create_dir_all(&strada).unwrap();
        let port = free_port();
        let shown = |path: &Path| path.to_str().unwrap().to_owned();
        let fill = |text: &str| {
            text.replace("<DIR>", &shown(&dir))
                .replace("<PORT>", &port.to_string())
        };
        for (path, content) in pairs(case, "files") {
            write(&dir.join(path), &fill(&content), 0o644);
        }
        for (path, content) in pairs(case, "portal") {
            write(&install.join("web-portal").join(path), &content, 0o644);
        }
        if flag(case, "built") {
            let dist = install.join("web-portal/dist");
            write(
                &dist.join("index.html"),
                "<html><head></head><body></body></html>\n",
                0o644,
            );
            write(&dist.join("assets/app.js"), "", 0o644);
        }
        let commands = dir.join("commands.log");
        let requests = dir.join("requests.log");
        let holder = flag(case, "occupy").then(|| TcpListener::bind(("127.0.0.1", port)).unwrap());

        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", shown(bin)))
            .env("HOME", &home)
            .env("STRADA_HOME", &strada)
            .env("STRADA_SOURCE_CHECKOUT", "false")
            .env("STRADA_INSTALL_ROOT", install)
            .env("SETUP_WIZARD_PORT", port.to_string())
            .env("TZ", "UTC")
            .env("SB_COMMANDS", &commands)
            .env("SB_REQUESTS", &requests)
            .env("SB_MODE", case.get("mode").map(text).unwrap_or_default())
            .env("SB_WIZARD_CHILD", "1")
            .envs(pairs(case, "env").into_iter().map(|(k, v)| (k, fill(&v))))
            .current_dir(&home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let mut stdin = child.stdin.take();
        let (stdout, out_reader) = collect(child.stdout.take().unwrap());
        let (stderr, err_reader) = collect(child.stderr.take().unwrap());
        let printed = || String::from_utf8_lossy(&stdout.lock().unwrap()).into_owned();
        let log = |path: &Path| fs::read_to_string(path).unwrap_or_default();

        let mut seen = 0;
        let steps = case.get("steps").and_then(Value::as_array).unwrap();
        let mut outcome = Ok(());
        for step in steps {
            let step = step.as_array().unwrap();
            let wait = text(&step[0]);
            let send = step[1].as_str().map(|s| s.to_string_lossy());
            outcome = match wait.as_str() {
                "<requests>" | "<commands>" => {
                    let file = if wait == "<requests>" {
                        &requests
                    } else {
                        &commands
                    };
                    let needle = send.unwrap_or_default();
                    until(&needle, || log(file).contains(&needle))
                }
                _ => {
                    let wait = fill(&wait);
                    let mut gone = false;
                    until(&wait, || {
                        gone = child.try_wait().unwrap().is_some();
                        printed()[seen..].contains(&wait) || gone
                    })
                    .and_then(|()| {
                        let at = printed()[seen..].find(&wait);
                        let at = at.ok_or_else(|| format!("left before {wait}"))?;
                        seen += at + wait.len();
                        match &send {
                            Some(line) => {
                                let (line, end) = match line.strip_suffix("<END>") {
                                    Some(last) => (fill(last), true),
                                    None => (fill(line) + "\n", false),
                                };
                                if let Some(pipe) = stdin.as_mut() {
                                    let _ = pipe.write_all(line.as_bytes());
                                }
                                if end {
                                    drop(stdin.take());
                                }
                            }
                            None => drop(stdin.take()),
                        }
                        Ok(())
                    })
                }
            };
            if outcome.is_err() {
                break;
            }
        }
        if flag(case, "kill") || outcome.is_err() {
            let _ = child.kill();
        }
        let mut status = None;
        let exited = until("the end", || {
            status = child.try_wait().unwrap();
            status.is_some()
        });
        if exited.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        out_reader.join().unwrap();
        err_reader.join().unwrap();
        drop(holder);
        let stderr = String::from_utf8_lossy(&stderr.lock().unwrap()).into_owned();
        outcome
            .and(exited)
            .map_err(|why| format!("{name}: {why}\n{}\n{stderr}", printed()))?;

        let mask = |text: &str| {
            // The times first: their digits can hold the port's.
            mask_times(text)
                .replace(&shown(&dir), "<DIR>")
                .replace(&shown(install), "<INSTALL>")
                .replace(&port.to_string(), "<PORT>")
                .replace(&(port + 1).to_string(), "<PORT+1>")
        };
        let code = match status.and_then(|s| s.code()) {
            Some(code) if !flag(case, "kill") => code.to_string(),
            _ => "null".to_owned(),
        };
        let dotenv = fs::read_to_string(strada.join(".env"))
            .map_or_else(|_| "null".to_owned(), |t| mask(&t));
        let mut files = Vec::new();
        tree(&strada, "", &mut files);
        Ok(vec![
            ("stdout", mask(&printed())),
            ("stderr", mask(&stderr)),
            ("code", code),
            ("dotenv", dotenv),
            ("commands", mask(&log(&commands))),
            ("requests", mask(&log(&requests).replace("hanging\n", ""))),
            ("files", files.join("\n")),
        ])
    }

    /// Ctrl+C at the first question, typed at a terminal: how the wizard ends and what it
    /// printed last. The original over the same two terminals gives the same.
    fn interrupted(root: &Path, install: &Path, prints_to_terminal: bool) -> (ExitStatus, bool) {
        let super::common::Pty { mut master, slave } = super::common::pty(80);
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root)
            .env("STRADA_HOME", root)
            .env("STRADA_INSTALL_ROOT", install)
            .env("SB_REQUESTS", root.join("requests.log"))
            .env("SB_MODE", "terminal")
            .env("SB_WIZARD_CHILD", "1")
            .stdin(slave.try_clone().unwrap())
            .stderr(Stdio::null());
        if prints_to_terminal {
            command.stdout(slave);
        } else {
            command.stdout(Stdio::piped());
            drop(slave);
            // macOS keeps a process that ends until its terminal's echo (`^C`) is read. The
            // thread ends with the terminal.
            drop(collect(master.try_clone().unwrap()));
        }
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
        let mut child = command.spawn().unwrap();
        // The terminal ends when the child's descriptors are the last ones.
        drop(command);
        let (printed, reader) = match child.stdout.take() {
            Some(pipe) => collect(pipe),
            None => collect(master.try_clone().unwrap()),
        };
        let shows = |text: &str| String::from_utf8_lossy(&printed.lock().unwrap()).contains(text);
        let asked = until("the question", || shows("? Unity project path: "));
        master.write_all(b"\x03").unwrap();
        let mut status = None;
        let ended = until("the end", || {
            status = child.try_wait().unwrap();
            status.is_some()
        });
        if ended.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        reader.join().unwrap();
        asked.and(ended).unwrap();
        (status.unwrap(), shows("Setup cancelled."))
    }

    fn check_interrupts(root: &Path, install: &Path) {
        let (status, cancelled) = interrupted(root, install, true);
        assert_eq!((status.code(), cancelled), (Some(0), true));
        // A `readline` that writes to a pipe leaves Ctrl+C to the system.
        let (status, cancelled) = interrupted(root, install, false);
        assert_eq!((status.signal(), cancelled), (Some(libc::SIGINT), false));
    }

    fn recorded(value: &Value) -> String {
        match value {
            Value::Null => "null".to_owned(),
            Value::String(s) => s.to_string_lossy(),
            Value::Number(n) => sb_js::number::number_to_string(*n),
            Value::Array(items) => items.iter().map(text).collect::<Vec<_>>().join("\n"),
            _ => panic!("an outcome of another kind"),
        }
    }

    /// Runs every case of the fixtures whose name holds the argument, if one is given.
    pub fn drive() -> ExitCode {
        let filter = std::env::args().skip(1).find(|a| !a.starts_with('-'));
        let fixtures =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-app/W10-SET2");
        let temp = TempDir::new().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        let install = root.join("install");
        write(
            &install.join("package.json"),
            "{\"name\":\"strada-brain\"}\n",
            0o644,
        );
        fs::create_dir_all(install.join("src/core")).unwrap();
        let bin = root.join("bin");
        fake_programs(&bin);
        if filter.is_none() {
            check_interrupts(&root, &install);
        }

        let (mut run, mut failed) = (0, 0);
        let mut files: Vec<PathBuf> = fs::read_dir(&fixtures)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .collect();
        files.sort();
        for file in files {
            let fixture = json::parse(&fs::read_to_string(&file).unwrap()).unwrap();
            for case in fixture.get("cases").and_then(Value::as_array).unwrap() {
                let name = text(case.get("name").unwrap());
                if filter.as_ref().is_some_and(|f| !name.contains(f.as_str())) {
                    continue;
                }
                run += 1;
                let expected = case.get("result").unwrap();
                let differences = match run_case(case, &root, &install, &bin) {
                    Err(why) => vec![why],
                    Ok(actual) => actual
                        .into_iter()
                        .filter_map(|(key, ours)| {
                            let theirs = recorded(expected.get(key).unwrap());
                            (ours != theirs)
                                .then(|| format!("{key}\n--- recorded\n{theirs}\n--- ours\n{ours}"))
                        })
                        .collect(),
                };
                if !differences.is_empty() {
                    failed += 1;
                    println!("FAILED {name}\n{}", differences.join("\n"));
                }
            }
        }
        println!("w10_set2_replay: {} passed, {failed} failed", run - failed);
        if failed == 0 && run > 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    }
}
