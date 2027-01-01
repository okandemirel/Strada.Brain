//! The `npm run build` / `npm test` behind a `verify:check_criterion`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_channels::channels::npm_check_command::{NpmCheckType, npm_check_invocation};
use sb_js::JsString;
use sb_log::secret_sanitizer::has_secrets;
use sb_proc::host::{
    Child, ChildEnv, ChildEvent, ExitStatus, Host, Listener, ProcError, SpawnOptions, Stdio,
};
use sb_rt::{TimerHandle, next_tick, set_timeout};

use super::WebChannel;

/// UTF-16 units kept of each output.
const MAX_OUTPUT: usize = 32 * 1024;
const TIMEOUT_MS: f64 = 30_000.0;
const KILL_MS: f64 = 35_000.0;

const ALLOWED_PREFIXES: [&str; 9] = [
    "PATH", "HOME", "USER", "LANG", "LC_", "TZ", "NODE_", "npm_", "TERM",
];

/// The names dropped whatever their prefix: `_API_KEY$`, `^OPENAI`, `PASSWORD` and the rest,
/// in either case of the ASCII letters.
fn is_blocked(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    let ends = ["_API_KEY", "_TOKEN", "_SECRET"];
    let starts = [
        "OPENAI",
        "ANTHROPIC",
        "GEMINI",
        "GOOGLE",
        "KIMI",
        "GROQ",
        "MISTRAL",
        "COHERE",
        "DEEPSEEK",
        "XAI",
        "HF_",
        "AWS_",
        "JWT_",
    ];
    // `^GH[POUSR]_` and `^XOX[BPAS]_?`.
    let grouped = |prefix: &str, letters: &[u8], tail: &str| {
        name.strip_prefix(prefix).is_some_and(|rest| {
            rest.bytes().next().is_some_and(|b| letters.contains(&b))
                && rest.get(1..).is_some_and(|rest| rest.starts_with(tail))
        })
    };
    ends.iter().any(|end| name.ends_with(end))
        || starts.iter().any(|start| name.starts_with(start))
        || grouped("GH", b"POUSR", "_")
        || grouped("XOX", b"BPAS", "")
        || name == "DATABASE_URL"
        || name.contains("PASSWORD")
        || name.contains("CREDENTIAL")
}

/// `text.split(/\r?\n/).slice(-20).join("\n")`.
fn tail(text: &[u16]) -> JsString {
    let mut lines: Vec<&[u16]> = text.split(|&unit| unit == u16::from(b'\n')).collect();
    let count = lines.len();
    for line in lines.iter_mut().take(count - 1) {
        if line.last() == Some(&u16::from(b'\r')) {
            *line = &line[..line.len() - 1];
        }
    }
    let from = count.saturating_sub(20);
    JsString::from_units(lines[from..].join(&u16::from(b'\n')))
}

fn append(buffer: &mut Vec<u16>, chunk: &[u8]) {
    if buffer.len() < MAX_OUTPUT {
        let text: Vec<u16> = String::from_utf8_lossy(chunk).encode_utf16().collect();
        let room = MAX_OUTPUT - buffer.len();
        buffer.extend_from_slice(&text[..text.len().min(room)]);
    }
}

type SpawnFn =
    fn(&dyn Host, &str, &[String], SpawnOptions, Listener) -> Result<Rc<dyn Child>, ProcError>;

/// What Node spawns for a line with `shell: true` on Windows: `process.env.comspec`, else
/// `cmd.exe`, which takes `/d /s /c "<line>"` as it is written; another shell takes `-c <line>`,
/// quoted as any argument is.
fn shelled(env: &[(String, String)], line: &str) -> (SpawnFn, String, Vec<String>) {
    let comspec = env
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("comspec"))
        .map(|(_, value)| value.as_str())
        .filter(|value| !value.is_empty())
        .unwrap_or("cmd.exe");
    // `/^(?:.*\\)?cmd(?:\.exe)?$/i`
    let name = comspec.rsplit('\\').next().unwrap_or_default();
    if name.eq_ignore_ascii_case("cmd") || name.eq_ignore_ascii_case("cmd.exe") {
        let line = format!("\"{line}\"");
        let args = ["/d", "/s", "/c", &line].map(str::to_owned).to_vec();
        (sb_proc::host::spawn_verbatim, comspec.to_owned(), args)
    } else {
        let args = ["-c", line].map(str::to_owned).to_vec();
        (sb_proc::host::spawn, comspec.to_owned(), args)
    }
}

/// One running check.
struct Run {
    channel: WebChannel,
    chat_id: String,
    task_id: String,
    criterion_id: String,
    check_type: &'static str,
    stdout: RefCell<Vec<u16>>,
    stderr: RefCell<Vec<u16>>,
    settled: Cell<bool>,
    timers: RefCell<Vec<TimerHandle>>,
}

impl Run {
    /// Releases the chat's slot and answers; only the first call counts.
    fn finish(&self, status: &str, evidence: Option<JsString>, error: Option<JsString>) {
        if self.settled.replace(true) {
            return;
        }
        self.channel
            .0
            .inflight_verify
            .borrow_mut()
            .remove(&self.chat_id);
        let mut rest = vec![("status", JsString::from(status))];
        for (key, value, limit) in [("evidence", evidence, 4000), ("error", error, 2000)] {
            if let Some(value) = value.filter(|value| !value.is_empty()) {
                rest.push((key, value.slice(0, Some(limit))));
            }
        }
        self.channel.send_check_result(
            &self.chat_id,
            self.task_id.as_str().into(),
            self.criterion_id.as_str().into(),
            rest,
        );
    }

    fn closed(&self, status: &ExitStatus) {
        for timer in self.timers.borrow().iter() {
            timer.clear();
        }
        if status.signal.as_deref() == Some("SIGTERM") {
            let why = format!("Check timed out after 30s ({})", self.check_type);
            self.finish("fail", None, Some(why.into()));
            return;
        }
        let out = tail(&self.stdout.borrow());
        if status.code == Some(0) {
            let evidence = if out.is_empty() {
                format!("{} passed", self.check_type).into()
            } else {
                out
            };
            self.finish("pass", Some(evidence), None);
        } else {
            let err = tail(&self.stderr.borrow());
            let error = if err.is_empty() {
                let code = status
                    .code
                    .map_or_else(|| "null".to_owned(), |code| code.to_string());
                format!("Exit code {code}").into()
            } else {
                err
            };
            self.finish("fail", Some(out), Some(error));
        }
    }
}

impl WebChannel {
    /// The environment of a check: what npm needs, without the secrets.
    fn verify_spawn_env(&self) -> Vec<(String, Option<String>)> {
        self.0
            .env
            .iter()
            .filter(|(name, value)| {
                !is_blocked(name)
                    && ALLOWED_PREFIXES
                        .iter()
                        .any(|prefix| name.starts_with(prefix))
                    // A sanitizer failure drops the variable.
                    && matches!(has_secrets(format!("{name}={value}")), Ok(false))
            })
            .map(|(name, value)| (name.clone(), Some(value.clone())))
            .collect()
    }

    pub(super) async fn run_verification(
        self,
        chat_id: String,
        task_id: String,
        criterion_id: String,
        check_type: &'static str,
        cwd: String,
    ) {
        // `fs.access` answers in a later turn of the loop.
        next_tick().await;
        let run = Rc::new(Run {
            channel: self.clone(),
            chat_id,
            task_id,
            criterion_id,
            check_type,
            stdout: RefCell::default(),
            stderr: RefCell::default(),
            settled: Cell::new(false),
            timers: RefCell::default(),
        });
        if !sb_log::node_fs::access(sb_js::path::join(&[&cwd, "package.json"])) {
            run.finish(
                "fail",
                None,
                Some("No package.json in the project directory — cannot run build/test.".into()),
            );
            return;
        }
        let kind = if check_type == "build" {
            NpmCheckType::Build
        } else {
            NpmCheckType::Test
        };
        let invocation = npm_check_invocation(kind, None);
        let heard = run.clone();
        // `shell: true` is Windows' alone here (`npm.cmd`): Node then runs the line under
        // the command interpreter, with the arguments as they are written.
        let (spawn, command, args): (SpawnFn, _, _) = if invocation.shell {
            shelled(&self.0.host.env(), &invocation.command)
        } else {
            (sb_proc::host::spawn, invocation.command, invocation.args)
        };
        let spawned = spawn(
            &*self.0.host,
            &command,
            &args,
            SpawnOptions {
                cwd: Some(cwd),
                env: ChildEnv::Object(self.verify_spawn_env()),
                detached: false,
                windows_hide: true,
                stdio: Stdio::Output,
            },
            Rc::new(move |event| match event {
                ChildEvent::Stdout(chunk) => append(&mut heard.stdout.borrow_mut(), &chunk),
                ChildEvent::Stderr(chunk) => append(&mut heard.stderr.borrow_mut(), &chunk),
                ChildEvent::Error(error) => {
                    heard.finish("fail", None, Some(format!("spawn error: {error}").into()));
                }
                ChildEvent::Close(status) => heard.closed(&status),
                _ => {}
            }),
        );
        let child: Rc<dyn Child> = match spawned {
            Ok(child) => child,
            Err(error) => return run.finish("fail", None, Some(error.to_string().into())),
        };
        let timers = [(TIMEOUT_MS, "SIGTERM"), (KILL_MS, "SIGKILL")].map(|(ms, signal)| {
            let child = child.clone();
            set_timeout(ms, move || {
                child.kill(signal);
            })
        });
        run.timers.borrow_mut().extend(timers);
    }
}

#[cfg(test)]
mod tests {
    use super::shelled;

    /// `child_process.normalizeSpawnArguments` under `shell: true` on Windows. Which spawn is
    /// taken cannot be compared, so it is told by what the host is given.
    #[test]
    fn another_shell_than_cmd_has_its_line_quoted_as_an_argument() {
        let of = |comspec: &str| {
            let env = [("ComSpec".to_owned(), comspec.to_owned())];
            let (spawn, file, args) = shelled(&env, "npm.cmd run test");
            (
                std::ptr::fn_addr_eq(spawn, sb_proc::host::spawn_verbatim as super::SpawnFn),
                file,
                args,
            )
        };
        for cmd in [r"C:\Windows\system32\cmd.exe", "CMD"] {
            let args = ["/d", "/s", "/c", "\"npm.cmd run test\""]
                .map(str::to_owned)
                .to_vec();
            assert_eq!(of(cmd), (true, cmd.to_owned(), args));
        }
        let args = ["-c", "npm.cmd run test"].map(str::to_owned).to_vec();
        assert_eq!(
            of(r"C:\tools\pwsh.exe"),
            (false, r"C:\tools\pwsh.exe".to_owned(), args)
        );
    }
}
