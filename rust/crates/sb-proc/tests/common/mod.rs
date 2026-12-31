//! The Rust side of `fixtures/sb-proc/world.ts`: the same scenarios, run on the port.

// Test code may unwrap; not every test binary uses every helper.
#![allow(clippy::unwrap_used, dead_code)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use sb_js::json::{Object, Value};
use sb_proc::daemon::deployment::bounded_process::{
    BoundedProcessOptions, OnSpawn, run_bounded_process_with,
};
use sb_proc::host::{
    Child, ChildEvent, ExitStatus, Host, Listener, ProcError, SpawnSpec, Stdio, SystemHost,
};
use sb_proc::utils::execFileNoThrow::exec_file_no_throw_with;
use sb_proc::utils::process_runner::{RunOptions, run_process_with};
use sb_replay::{TempDir, number, object, to_number};
use sb_rt::{AbortController, AbortReason, Thrown};

pub fn text(value: &Value) -> String {
    value.as_str().unwrap().to_utf8().unwrap()
}

pub fn list(value: &Value) -> &[Value] {
    value.as_array().unwrap()
}

pub fn strings(value: &Value) -> Vec<String> {
    list(value).iter().map(text).collect()
}

fn pairs(value: &Value) -> Vec<(String, Option<String>)> {
    list(value)
        .iter()
        .map(|pair| {
            let pair = list(pair);
            let value = (pair[1] != Value::Null).then(|| text(&pair[1]));
            (text(&pair[0]), value)
        })
        .collect()
}

/// A number of a scenario: `"NaN"` and `"Infinity"` are written as text.
fn num(value: &Value) -> f64 {
    match value.as_str() {
        Some(s) => s.to_utf8().unwrap().parse().unwrap(),
        None => to_number(value),
    }
}

fn row<const N: usize>(items: [Value; N]) -> Value {
    Value::from(items.to_vec())
}

fn thrown(error: &ProcError) -> Value {
    let mut out: Object = [
        ("name", Value::from(error.name())),
        ("message", Value::from(error.to_string())),
    ]
    .into_iter()
    .collect();
    if let Some(code) = error.code() {
        out.insert("code", code);
    }
    Value::Object(out)
}

/// The time of a short run is the machine's; past four seconds it says which timer fired. The
/// timers are due a little after the recorded second: a loaded machine may be late, never early.
fn seconds(since: Instant) -> Value {
    let ms = since.elapsed().as_millis();
    if ms < 4000 {
        Value::from("short")
    } else {
        // A timer of exactly 5 s, seen from a clock started a moment after it.
        number(((ms + 100) / 1000) as f64)
    }
}

#[derive(Clone, Default)]
pub struct Log(Rc<RefCell<Vec<Value>>>);

impl Log {
    pub fn push(&self, entry: Value) {
        self.0.borrow_mut().push(entry);
    }

    pub fn take(&self) -> Vec<Value> {
        self.0.take()
    }
}

/// What the scenario's call answers: the log gets `result` or `reject`.
async fn call(
    host: Rc<dyn Host>,
    scenario: &Value,
    signal: Option<sb_rt::AbortSignal>,
    on_spawn: Option<OnSpawn>,
    abort_after: Option<(f64, AbortController)>,
) -> Result<Value, ProcError> {
    let kind = text(scenario.get("fn").unwrap());
    let o = scenario.get("options").unwrap();
    let get = |name: &str| o.get(name);
    let command = text(get("command").unwrap());
    let args = get("args").map(strings);
    let env = get("env").map(pairs);
    let arm = move || {
        if let Some((ms, controller)) = abort_after {
            sb_rt::set_timeout(ms, move || controller.abort(AbortReason::Aborted));
        }
    };
    match kind.as_str() {
        "run" => {
            let running = run_process_with(
                host,
                RunOptions {
                    command,
                    args: args.unwrap_or_default(),
                    cwd: text(get("cwd").unwrap()),
                    timeout_ms: num(get("timeoutMs").unwrap()),
                    env,
                    max_output: get("maxOutput").map(num),
                    signal,
                },
            );
            arm();
            let result = running.await?;
            let mut out: Object = [
                ("stdout", Value::from(result.stdout)),
                ("stderr", Value::from(result.stderr)),
                ("stdoutDropped", number(result.stdout_dropped as f64)),
                ("stderrDropped", number(result.stderr_dropped as f64)),
                ("exitCode", number(f64::from(result.exit_code))),
                ("timedOut", Value::from(result.timed_out)),
            ]
            .into_iter()
            .collect();
            if result.cancelled {
                out.insert("cancelled", true);
            }
            Ok(Value::Object(out))
        }
        "exec" => {
            let extra: Option<Vec<(String, String)>> = get("extraEnv").map(|extra| {
                pairs(extra)
                    .into_iter()
                    .map(|(k, v)| (k, v.unwrap()))
                    .collect()
            });
            let cwd = get("cwd").map(text);
            let running = exec_file_no_throw_with(
                host,
                &command,
                &args.unwrap_or_default(),
                get("timeoutMs").map(num),
                extra.as_deref(),
                cwd.as_deref(),
            );
            arm();
            let result = running.await?;
            let mut out: Object = [
                ("exitCode", number(f64::from(result.exit_code))),
                ("stdout", Value::from(result.stdout)),
                ("stderr", Value::from(result.stderr)),
            ]
            .into_iter()
            .collect();
            if let Some(timed_out) = result.timed_out {
                out.insert("timedOut", timed_out);
            }
            Ok(Value::Object(out))
        }
        _ => {
            let running = run_bounded_process_with(
                host,
                BoundedProcessOptions {
                    command,
                    args,
                    cwd: text(get("cwd").unwrap()),
                    env,
                    timeout_ms: num(get("timeoutMs").unwrap()),
                    max_output_chars: num(get("maxOutputChars").unwrap()),
                    kill_tree_on_exit: get("killTreeOnExit").is_some(),
                    on_spawn,
                },
            );
            arm();
            let result = running.await?;
            let mut out: Object = [
                (
                    "exitCode",
                    result
                        .exit_code
                        .map_or(Value::Null, |code| number(f64::from(code))),
                ),
                ("signal", result.signal.map_or(Value::Null, Value::from)),
                ("stdout", Value::from(result.stdout)),
                ("stderr", Value::from(result.stderr)),
                ("timedOut", Value::from(result.timed_out)),
            ]
            .into_iter()
            .collect();
            if let Some(error) = &result.error {
                out.insert("error", thrown(error));
            }
            Ok(Value::Object(out))
        }
    }
}

/// Every string of a value, keys too, changed.
fn deep(value: &Value, change: &dyn Fn(&str) -> String) -> Value {
    match value {
        Value::String(s) => match s.to_utf8() {
            Some(s) => Value::from(change(&s)),
            None => value.clone(),
        },
        Value::Array(items) => {
            Value::from(items.iter().map(|v| deep(v, change)).collect::<Vec<_>>())
        }
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (change(&k.to_string_lossy()), deep(v, change)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// A real command, in a folder of its own.
pub async fn run_real(scenario: Value) -> Value {
    let dir = TempDir::new().unwrap();
    for file in scenario.get("files").map(list).unwrap_or_default() {
        let file = list(file);
        let path = dir.join(&text(&file[0]));
        if file[1] == Value::Null {
            std::fs::create_dir(&path).unwrap();
        } else {
            std::fs::write(&path, text(&file[1])).unwrap();
        }
        // A mode means nothing where there are no modes: the real commands run on POSIX only.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = to_number(&file[2]) as u32;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        }
    }
    let at = dir.path();
    let scenario = deep(&scenario, &|s| s.replace("$T", &at));
    let log = Log::default();
    let controller = AbortController::new();
    let abort_after = scenario.get("abortAfterMs").map(to_number);
    if abort_after == Some(0.0) {
        controller.abort(AbortReason::Aborted);
    }
    let on_spawn = scenario.get("onSpawn").map(|how| -> OnSpawn {
        let (how, log) = (text(how), log.clone());
        Box::new(move |child: &Rc<dyn Child>| {
            let kind = if child.pid().is_some() {
                "number"
            } else {
                "undefined"
            };
            log.push(row(["onSpawn".into(), kind.into()]));
            match how.as_str() {
                "throw" => Err(Thrown("refused by onSpawn".to_owned())),
                "kill" => {
                    child.kill("SIGKILL");
                    Ok(())
                }
                _ => Ok(()),
            }
        })
    });
    let started = Instant::now();
    let outcome = call(
        Rc::new(SystemHost::default()),
        &scenario,
        abort_after.map(|_| controller.signal().clone()),
        on_spawn,
        abort_after
            .filter(|ms| *ms > 0.0)
            .map(|ms| (ms, controller.clone())),
    )
    .await;
    log.push(match outcome {
        Ok(result) => row(["result".into(), result]),
        Err(error) => row(["reject".into(), thrown(&error)]),
    });
    log.push(row(["seconds".into(), seconds(started)]));
    if let Some(ms) = scenario.get("waitMs") {
        sb_rt::sleep(to_number(ms)).await;
    }
    for name in scenario.get("look").map(strings).unwrap_or_default() {
        let exists = std::path::Path::new(&dir.join(&name)).exists();
        log.push(row(["exists".into(), name.into(), exists.into()]));
    }
    deep(&Value::from(log.take()), &|s| s.replace(&at, "$T"))
}

/// The scripted system: it answers from the scenario and writes down what it is asked.
struct Scripted {
    scenario: Value,
    log: Log,
    started: Instant,
    controller: AbortController,
    listener: RefCell<Option<Listener>>,
    this: Cell<Option<std::rc::Weak<Scripted>>>,
}

impl Scripted {
    fn flag(&self, name: &str) -> Option<String> {
        self.scenario.get(name).map(text)
    }

    /// `play` of world.ts.
    fn play(self: &Rc<Self>, steps: Option<&Value>) {
        let Some(steps) = steps.map(|steps| list(steps).to_vec()) else {
            return;
        };
        let this = self.clone();
        sb_rt::detach("play", async move {
            for step in steps {
                let step = list(&step);
                let op = text(&step[0]);
                if op == "sleep" {
                    sb_rt::sleep(to_number(&step[1])).await;
                } else {
                    sb_rt::set_immediate().await;
                }
                let bytes = || {
                    let hex = text(&step[1]);
                    (0..sb_js::len16(&hex) / 2)
                        .map(|i| {
                            u8::from_str_radix(hex.get(2 * i..2 * i + 2).unwrap(), 16).unwrap()
                        })
                        .collect::<Vec<u8>>()
                };
                let status = || ExitStatus {
                    code: step[1].as_number().map(|n| n as i32),
                    signal: step[2].as_str().map(|s| s.to_string_lossy()),
                };
                let event = match op.as_str() {
                    "out" => ChildEvent::Stdout(bytes()),
                    "err" => ChildEvent::Stderr(bytes()),
                    "end" if text(&step[1]) == "out" => ChildEvent::StdoutEnd,
                    "end" => ChildEvent::StderrEnd,
                    "exit" => ChildEvent::Exit(status()),
                    "close" => ChildEvent::Close(status()),
                    "error" => ChildEvent::Error(ProcError::System {
                        code: text(&step[1]),
                        message: text(&step[2]),
                    }),
                    "abort" => {
                        this.controller.abort(AbortReason::Aborted);
                        continue;
                    }
                    _ => continue,
                };
                let listener = this.listener.borrow().clone().unwrap();
                listener(event);
            }
            Ok(())
        });
    }

    fn on(&self, key: &str) -> Option<Value> {
        self.scenario.get("on").and_then(|on| on.get(key)).cloned()
    }

    fn me(&self) -> Rc<Scripted> {
        let weak = self.this.take().unwrap();
        let strong = weak.upgrade().unwrap();
        self.this.set(Some(weak));
        strong
    }
}

struct ScriptedChild(Rc<Scripted>, Option<i32>);

impl Child for ScriptedChild {
    fn pid(&self) -> Option<i32> {
        self.1
    }

    fn kill(&self, signal: &str) -> bool {
        self.0.log.push(row([
            "child.kill".into(),
            signal.into(),
            seconds(self.0.started),
        ]));
        let steps = self.0.on(&format!("child.kill:{signal}"));
        self.0.play(steps.as_ref());
        if self.0.scenario.get("killRefused").is_none() {
            return true;
        }
        let listener = self.0.listener.borrow().clone().unwrap();
        listener(ChildEvent::Error(ProcError::System {
            code: "EPERM".to_owned(),
            message: "kill EPERM".to_owned(),
        }));
        false
    }
}

struct Killer;

impl Child for Killer {
    fn pid(&self) -> Option<i32> {
        Some(1)
    }

    fn kill(&self, _signal: &str) -> bool {
        true
    }
}

struct Outer(Rc<Scripted>);

impl Host for Outer {
    fn platform(&self) -> String {
        self.0
            .flag("platform")
            .unwrap_or_else(|| "linux".to_owned())
    }

    fn env(&self) -> Vec<(String, String)> {
        let env = self
            .0
            .scenario
            .get("hostEnv")
            .map(pairs)
            .unwrap_or_default();
        env.into_iter().map(|(k, v)| (k, v.unwrap())).collect()
    }

    fn exec_path(&self) -> String {
        self.0
            .flag("execPath")
            .unwrap_or_else(|| "/usr/bin/node".to_owned())
    }

    fn exists(&self, path: &str) -> bool {
        self.0.log.push(row(["exists".into(), path.into()]));
        self.0
            .scenario
            .get("present")
            .is_some_and(|present| strings(present).iter().any(|p| p == path))
    }

    fn now(&self) -> f64 {
        0.0
    }

    fn spawn(&self, spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        let script = self.0.me();
        let eperm = || ProcError::System {
            message: "spawn EPERM".to_owned(),
            code: "EPERM".to_owned(),
        };
        let args = Value::from(spec.args.clone());
        let taskkill = self.0.flag("taskkill").unwrap_or_default();
        // `execFile` is the only caller that pipes stdin.
        if spec.stdio == Stdio::All {
            self.0.log.push(row([
                "execFile".into(),
                spec.file.into(),
                args,
                seconds(self.0.started),
            ]));
            if taskkill == "throw" {
                return Err(eperm());
            }
            let steps = self.0.on("taskkill");
            sb_rt::detach("taskkill", async move {
                sb_rt::set_immediate().await;
                if taskkill == "error" {
                    listener(ChildEvent::Error(ProcError::System {
                        message: "spawn taskkill.exe ENOENT".to_owned(),
                        code: "ENOENT".to_owned(),
                    }));
                } else {
                    listener(ChildEvent::Close(ExitStatus {
                        code: Some(if taskkill == "exit128" { 128 } else { 0 }),
                        signal: None,
                    }));
                }
                script.play(steps.as_ref());
                Ok(())
            });
            return Ok(Rc::new(Killer));
        }
        let env = spec.env.map_or(Value::Null, |env| {
            Value::from(
                env.into_iter()
                    .map(|(k, v)| row([k.into(), v.into()]))
                    .collect::<Vec<_>>(),
            )
        });
        let stdio = if spec.stdio == Stdio::Ignore {
            "ignore"
        } else {
            "ignore,pipe,pipe"
        };
        self.0.log.push(row([
            "spawn".into(),
            spec.file.clone().into(),
            args,
            object([
                ("cwd", spec.cwd.map_or(Value::Null, Value::from)),
                ("detached", spec.detached.into()),
                ("windowsHide", spec.windows_hide.into()),
                ("stdio", stdio.into()),
                ("env", env),
            ]),
        ]));
        if spec.file == "taskkill" {
            if taskkill == "throw" {
                return Err(eperm());
            }
            if taskkill == "error" {
                sb_rt::detach("killer", async move {
                    sb_rt::set_immediate().await;
                    listener(ChildEvent::Error(ProcError::System {
                        message: "spawn taskkill ENOENT".to_owned(),
                        code: "ENOENT".to_owned(),
                    }));
                    Ok(())
                });
            } else {
                script.play(self.0.on("taskkill").as_ref());
            }
            return Ok(Rc::new(Killer));
        }
        if let Some(thrown) = self.0.scenario.get("spawnThrows") {
            return Err(ProcError::System {
                code: text(&list(thrown)[0]),
                message: text(&list(thrown)[1]),
            });
        }
        *self.0.listener.borrow_mut() = Some(listener);
        script.play(self.0.scenario.get("steps"));
        let pid = match self.0.scenario.get("pid") {
            Some(Value::Null) => None,
            _ => Some(4321),
        };
        Ok(Rc::new(ScriptedChild(script, pid)))
    }

    fn kill(&self, pid: f64, signal: &str) -> bool {
        self.0.log.push(row([
            "kill".into(),
            if pid == 0.0 && pid.is_sign_negative() {
                "-0".into()
            } else {
                number(pid)
            },
            signal.into(),
            seconds(self.0.started),
        ]));
        let steps = self.0.on(&format!("kill:{signal}"));
        self.0.me().play(steps.as_ref());
        self.0.scenario.get("killThrows").is_none()
    }
}

/// A scripted scenario; to be run inside `sb_rt::run`.
pub async fn run_scripted(scenario: Value) -> Value {
    let log = Log::default();
    let controller = AbortController::new();
    let script = Rc::new(Scripted {
        scenario: scenario.clone(),
        log: log.clone(),
        started: Instant::now(),
        controller: controller.clone(),
        listener: RefCell::default(),
        this: Cell::default(),
    });
    script.this.set(Some(Rc::downgrade(&script)));
    if scenario.get("abortedAtStart").is_some() {
        controller.abort(AbortReason::Aborted);
    }
    let on_spawn = scenario.get("onSpawn").map(|how| -> OnSpawn {
        let (how, log) = (text(how), log.clone());
        Box::new(move |_: &Rc<dyn Child>| {
            log.push(row(["onSpawn".into()]));
            if how == "throw" {
                return Err(Thrown("refused by onSpawn".to_owned()));
            }
            Ok(())
        })
    });
    let signal = scenario.get("signal").map(|_| controller.signal().clone());
    let started = script.started;
    let outcome = call(
        Rc::new(Outer(script.clone())),
        &scenario,
        signal,
        on_spawn,
        None,
    )
    .await;
    log.push(match outcome {
        Ok(result) => row(["result".into(), result, seconds(started)]),
        Err(error) => row(["reject".into(), thrown(&error)]),
    });
    sb_rt::sleep(scenario.get("afterMs").map_or(30.0, to_number)).await;
    Value::from(log.take())
}
