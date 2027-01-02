//! `scripts/ci/first-run-rehearsal.mjs`: the path a new developer walks, performed in a
//! throwaway home and project: `doctor` unconfigured, a configuration written through the
//! product's persistence, `doctor` again.

use std::fs;
use std::future::Future;
use std::io::Write as _;
use std::path::Path;
use std::pin::Pin;
use std::rc::Rc;

use sb_config::env_file::{PersistSetupOptions, persist_setup};
use sb_js::json::{Object, Value, stringify_pretty};
use sb_js::number::number_to_string;
use sb_js::{JsString, Regex, path};
use sb_log::runtime_paths::Env;
use sb_proc::host::{
    ErrorCode, ExecError, ExecFileOptions, SystemHost, exec_file, exec_file_buffered,
};
use sb_rt::Task;

use crate::scripts::support::{
    date_now, exists, fs_error, make_dirs, make_temp, read_text, remove, uncaught,
};

const DOCTOR_MAX_BUFFER: usize = 20 * 1024 * 1024;

const OWNED_KEYS: [&str; 4] = [
    "UNITY_PROJECT_PATH",
    "STRADA_LANGUAGE",
    "WEB_PORT",
    "PROVIDER_CHAIN",
];

/// Writes `lines` into the `.env` at the path, owning the keys; answers `diskMatchesCommit`, or
/// what the failed write said on its stderr.
pub type Persist =
    dyn Fn(String, Vec<String>, Vec<String>) -> Pin<Box<dyn Future<Output = Result<bool, String>>>>;

/// What the rehearsal runs.
pub struct Tools {
    pub env: Env,
    pub repo_root: String,
    pub cwd: String,
    /// The program that is `strada doctor`, and its arguments.
    pub doctor: Vec<String>,
    pub persist: Rc<Persist>,
}

/// Production's persistence, in this process.
#[must_use]
pub fn production_persist() -> Rc<Persist> {
    Rc::new(|env_path, lines, owned_keys| {
        Box::pin(async move {
            let options = PersistSetupOptions {
                owned_keys,
                ..PersistSetupOptions::default()
            };
            persist_setup(&env_path, &lines, &options)
                .await
                .map(|result| result.disk_matches_commit)
                .map_err(|e| format!("{}: {e}", e.name()))
        })
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Pass,
    Fail,
    NotRun,
}

impl State {
    fn name(self) -> &'static str {
        match self {
            State::Pass => "pass",
            State::Fail => "fail",
            State::NotRun => "not-run",
        }
    }
}

/// One row of the rehearsal. `not-run` never counts as a pass.
struct Step {
    id: &'static str,
    what: &'static str,
    state: State,
    detail: JsString,
    ms: f64,
}

fn step(id: &'static str, what: &'static str) -> Step {
    Step {
        id,
        what,
        state: State::NotRun,
        detail: JsString::from(""),
        ms: 0.0,
    }
}

const NOT_MEASURED: [(&str, &str, &str); 3] = [
    (
        "human-trial",
        "8–12 new developers, ≥70% finished inside an hour unaided (the plan's measure)",
        "needs people; nothing on this machine can stand in for them",
    ),
    (
        "wizard-ui",
        "the setup wizard's own screens (web and terminal)",
        "this rehearsal drives the persistence contract, not a browser",
    ),
    (
        "first-campaign-plan",
        "the first campaign's plan from a GDD",
        "needs a live provider; the rehearsal does not spend the user's credit",
    ),
];

#[derive(Default)]
struct Args {
    json: Option<String>,
    keep: bool,
    help: bool,
}

fn parse_args(argv: &[String]) -> Result<Args, String> {
    let mut args = Args::default();
    let mut rest = argv.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--json" => args.json = rest.next().cloned(),
            "--keep" => args.keep = true,
            "--help" => args.help = true,
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(args)
}

struct Doctor {
    code: i64,
    out: String,
    ms: f64,
    missing_tool: Option<&'static str>,
}

fn matches(pattern: &str, flags: &str, text: &str) -> bool {
    Regex::new(pattern, flags).is_ok_and(|mut re| re.test(text).unwrap_or_default())
}

/// The executable or loader this environment does not have, if that is why.
fn missing_tool(code: Option<&ErrorCode>, message: &str, stderr: &str) -> Option<&'static str> {
    if matches!(code, Some(ErrorCode::Name(name)) if name == "ENOENT") {
        return Some("npx (or node) is not on PATH");
    }
    let text = format!("{message}\n{stderr}");
    matches(
        r"ERR_UNKNOWN_FILE_EXTENSION|Cannot find module 'tsx'|tsx: not found|command not found",
        "i",
        &text,
    )
    .then_some("the tsx loader is not installed (run npm install)")
}

/// `execFile` as `util.promisify` gives it: the error, if any, beside both outputs.
async fn run(
    program: &str,
    args: &[String],
    cwd: &str,
    env: Env,
    max_buffer: Option<usize>,
) -> (Option<ExecError>, String, String) {
    let host = SystemHost::with_exec_path(String::new());
    let options = ExecFileOptions {
        cwd: Some(cwd.to_owned()),
        env: Some(env.into_iter().map(|(k, v)| (k, Some(v))).collect()),
        ..ExecFileOptions::default()
    };
    let answer = Task::pending();
    let settle = answer.clone();
    let done = move |error, stdout: JsString, stderr: JsString| {
        settle.settle((error, stdout.to_string_lossy(), stderr.to_string_lossy()));
    };
    let started = match max_buffer {
        Some(max) => exec_file_buffered(&host, program, args, options, max, done),
        None => exec_file(&host, program, args, options, done),
    };
    let thrown = |message: String, code: Option<&str>| {
        let error = ExecError {
            message,
            code: ErrorCode::Name(code.unwrap_or_default().to_owned()),
            killed: false,
        };
        (Some(error), String::new(), String::new())
    };
    match started {
        Err(e) => thrown(e.to_string(), e.code()),
        Ok(()) => answer.await,
    }
}

async fn doctor(tools: &Tools, home: &str, project: &str) -> Doctor {
    let started = date_now();
    let mut env = tools.env.clone();
    for (key, value) in [
        ("HOME", home),
        ("STRADA_HOME", home),
        // The whole point: a fresh install's configuration lives in the app home, never in
        // this checkout.
        ("STRADA_SOURCE_CHECKOUT", "false"),
        ("UNITY_PROJECT_PATH", project),
    ] {
        env.insert(key.to_owned(), value.to_owned());
    }
    let (program, args) = tools
        .doctor
        .split_first()
        .map_or(("", &[][..]), |(p, a)| (p.as_str(), a));
    let (error, stdout, stderr) = run(
        program,
        args,
        &tools.repo_root,
        env,
        Some(DOCTOR_MAX_BUFFER),
    )
    .await;
    let out = format!("{stdout}\n{stderr}");
    let ms = date_now() - started;
    match error {
        None => Doctor {
            code: 0,
            out,
            ms,
            missing_tool: None,
        },
        Some(error) => Doctor {
            code: match error.code {
                ErrorCode::Exit(code) => code,
                _ => 1,
            },
            out,
            ms,
            // A tool that is not there is not a failing doctor.
            missing_tool: missing_tool(Some(&error.code), &error.message, &stderr),
        },
    }
}

async fn unity_project(tools: &Tools, root: &str) -> Result<(), String> {
    for dir in ["Assets", "ProjectSettings", "Packages"] {
        make_dirs(&path::join(&[root, dir]))?;
    }
    for (file, text) in [
        (
            "ProjectSettings/ProjectVersion.txt",
            "m_EditorVersion: 6000.3.22f1\n",
        ),
        ("Packages/manifest.json", "{\"dependencies\":{}}\n"),
    ] {
        let file = path::join(&[root, file]);
        fs::write(&file, text).map_err(|e| fs_error(&e, "open", &file))?;
    }
    // A new developer's project is a clone, so it is a repository. With no usable git the
    // matrix says so.
    let mut env = tools.env.clone();
    env.insert(
        "DEVELOPER_DIR".to_owned(),
        "/Library/Developer/CommandLineTools".to_owned(),
    );
    let args = ["init".to_owned(), "-q".to_owned()];
    let _ = run("git", &args, root, env, None).await;
    Ok(())
}

struct Written {
    disk_matches_commit: bool,
    error: JsString,
    missing_tool: Option<&'static str>,
}

async fn write_config(tools: &Tools, env_path: &str, project: &str) -> Written {
    let lines = vec![
        format!("UNITY_PROJECT_PATH={project}"),
        "STRADA_LANGUAGE=en".to_owned(),
        "WEB_PORT=3000".to_owned(),
        // A configuration that validates needs a provider; Ollama needs no credential.
        "PROVIDER_CHAIN=ollama".to_owned(),
    ];
    let owned = OWNED_KEYS.map(str::to_owned).to_vec();
    match (tools.persist)(env_path.to_owned(), lines, owned).await {
        Ok(disk_matches_commit) => Written {
            disk_matches_commit,
            error: JsString::from(""),
            missing_tool: None,
        },
        Err(stderr) => Written {
            disk_matches_commit: false,
            error: JsString::from(stderr.as_str()).slice(0, Some(300)),
            missing_tool: missing_tool(None, "", &stderr),
        },
    }
}

async fn rehearse(
    tools: &Tools,
    home: &str,
    project: &str,
    steps: &mut [Step; 3],
) -> Result<(), String> {
    let [unconfigured, write, configured] = steps;

    // 1. Unconfigured.
    let result = doctor(tools, home, project).await;
    unconfigured.ms = result.ms;
    let says_no_env = matches(r"No \.env file was found", "i", &result.out);
    let names_setup = matches(r"strada setup|setup:web", "i", &result.out);
    let blocking = matches(r"blocking issues", "i", &result.out) || result.code != 0;
    if let Some(missing) = result.missing_tool {
        unconfigured.detail = JsString::from(format!("not run: {missing}").as_str());
    } else if says_no_env && names_setup && blocking {
        unconfigured.state = State::Pass;
        unconfigured.detail = JsString::from(
            "failed with blocking issues, said no .env was found and named the setup command",
        );
    } else {
        unconfigured.state = State::Fail;
        unconfigured.detail = JsString::from(
            format!(
                "expected a blocking failure naming the missing .env and the setup command; \
                 saw noEnv={says_no_env} namesSetup={names_setup} blocking={blocking}"
            )
            .as_str(),
        );
    }

    // 2. Write a configuration the way the wizard does.
    let started = date_now();
    let env_path = path::join(&[home, ".env"]);
    let written = write_config(tools, &env_path, project).await;
    write.ms = date_now() - started;
    let on_disk = if exists(&env_path) {
        read_text(&env_path)?
    } else {
        String::new()
    };
    let ok = written.disk_matches_commit && on_disk.contains(project);
    write.state = match written.missing_tool {
        Some(_) => State::NotRun,
        None if ok => State::Pass,
        None => State::Fail,
    };
    write.detail = if let Some(missing) = written.missing_tool {
        JsString::from(format!("not run: {missing}").as_str())
    } else if ok {
        JsString::from(format!("wrote {env_path} and read back the project path").as_str())
    } else {
        let file = if on_disk.is_empty() {
            "was not written"
        } else {
            "does not name the project"
        };
        let mut detail = JsString::from(
            format!(
                "diskMatchesCommit={}; the file {file}",
                written.disk_matches_commit
            )
            .as_str(),
        );
        if !written.error.units().is_empty() {
            detail.push_str("; ");
            detail.push(&written.error);
        }
        detail
    };

    // 3. Configured.
    let result = doctor(tools, home, project).await;
    configured.ms = result.ms;
    let config_passes = matches(r"\[PASS\] Configuration", "", &result.out);
    let matrix_shown = matches("Supported project matrix", "", &result.out);
    let names_missing = matches(r"Strada\.Core", "", &result.out);
    // The doctor must not crash on a configuration it dislikes either.
    let crashed = matches(
        "Cannot read properties of undefined|Unhandled Rejection",
        "",
        &result.out,
    );
    if let Some(missing) = result.missing_tool {
        configured.detail = JsString::from(format!("not run: {missing}").as_str());
    } else if config_passes && matrix_shown && names_missing && !crashed {
        configured.state = State::Pass;
        configured.detail = JsString::from(
            "configuration passed and the matrix named what the project still lacks",
        );
    } else {
        configured.state = State::Fail;
        configured.detail = JsString::from(
            format!(
                "configPasses={config_passes} matrixShown={matrix_shown} namesMissing={names_missing} crashed={crashed}"
            )
            .as_str(),
        );
    }
    Ok(())
}

fn report_json(verdict: &str, exit_code: u8, steps: &[Step]) -> Value {
    let mut report = Object::new();
    report.insert("verdict", Value::from(verdict));
    report.insert("exitCode", Value::Number(f64::from(exit_code)));
    let steps = steps
        .iter()
        .map(|s| {
            let mut row = Object::new();
            row.insert("id", Value::from(s.id));
            row.insert("what", Value::from(s.what));
            row.insert("state", Value::from(s.state.name()));
            row.insert("detail", Value::String(s.detail.clone()));
            row.insert("ms", Value::Number(s.ms));
            Value::Object(row)
        })
        .collect();
    report.insert("steps", Value::Array(steps));
    let not_measured = NOT_MEASURED
        .iter()
        .map(|(id, what, why)| {
            let mut row = Object::new();
            row.insert("id", Value::from(*id));
            row.insert("what", Value::from(*what));
            row.insert("why", Value::from(*why));
            Value::Object(row)
        })
        .collect();
    report.insert("notMeasured", Value::Array(not_measured));
    Value::Object(report)
}

/// `writeFileSync` of a path as it is given: from the working directory, its last `/` kept.
fn write_file(cwd: &str, file: &str, text: &str) -> Result<(), String> {
    let mut opened =
        fs::File::create(Path::new(cwd).join(file)).map_err(|e| fs_error(&e, "open", file))?;
    opened
        .write_all(text.as_bytes())
        .map_err(|e| format!("{}, write", sb_log::node_fs::reason(&e)))
}

/// What the run printed and how it ends.
#[derive(Clone)]
struct Outcome {
    report: String,
    /// The exit code, or what the write of `--json` threw.
    end: Result<u8, String>,
}

async fn rehearsal(tools: &Tools, args: &Args) -> Result<Outcome, String> {
    let home = make_temp(&tools.env, "strada-first-run-home-")?;
    let project = make_temp(&tools.env, "strada-first-run-project-")?;
    unity_project(tools, &project).await?;
    let mut steps = [
        step(
            "doctor-unconfigured",
            "strada doctor on an install with no configuration",
        ),
        step(
            "write-config",
            "a configuration written through production's persistence and read back",
        ),
        step(
            "doctor-configured",
            "strada doctor again: configuration passes and the project matrix appears",
        ),
    ];

    let rehearsed = rehearse(tools, &home, &project, &mut steps).await;
    if !args.keep {
        remove(&home)?;
        remove(&project)?;
    }
    rehearsed?;

    let failed = steps.iter().any(|s| s.state == State::Fail);
    let not_run = steps.iter().any(|s| s.state == State::NotRun);
    let (verdict, exit_code) = if failed {
        ("FAILED", 1)
    } else if not_run {
        ("NOT PROVEN", 3)
    } else {
        ("PROVEN", 0)
    };

    let mut lines: Vec<String> = [
        "",
        "FIRST-RUN REHEARSAL (plan 6.8)",
        "==============================",
        "The path a new developer walks, performed in a throwaway home and project.",
        "",
    ]
    .map(str::to_owned)
    .to_vec();
    for s in &steps {
        let label = match s.state {
            State::Pass => "PASS",
            State::Fail => "FAIL",
            State::NotRun => "NOT RUN",
        };
        lines.push(format!(
            "  [{label:<7}] {} ({} ms)",
            s.what,
            number_to_string(s.ms)
        ));
        lines.push(format!("             {}", s.detail.to_string_lossy()));
    }
    lines.push(String::new());
    lines.push("NOT MEASURED (never folded into the verdict)".to_owned());
    for (_, what, why) in NOT_MEASURED {
        lines.push(format!("  [NOT MEASURED] {what}\n                 {why}"));
    }
    lines.push(String::new());
    lines.push(format!("VERDICT: {verdict}   exit {exit_code}"));
    lines.push(
        "exit contract: 0=every step ran and passed  1=ran and failed  3=a step did NOT run"
            .to_owned(),
    );
    lines.push(String::new());
    let report = lines.join("\n");

    let mut end = Ok(exit_code);
    if let Some(file) = args.json.as_deref().filter(|f| !f.is_empty()) {
        let mut text = stringify_pretty(&report_json(verdict, exit_code, &steps), "  ")
            .map_err(|e| e.message)?;
        text.push('\n');
        if let Err(message) = write_file(&tools.cwd, file, &text) {
            end = Err(message);
        }
    }
    Ok(Outcome { report, end })
}

/// The command line.
pub fn main(
    argv: &[String],
    tools: Tools,
    out: &mut dyn FnMut(&str),
    err: &mut dyn FnMut(&str),
) -> u8 {
    let args = match parse_args(argv) {
        Ok(args) => args,
        Err(error) => {
            err(&format!("first-run-rehearsal: {error}"));
            return 2;
        }
    };
    if args.help {
        out("usage: node scripts/ci/first-run-rehearsal.mjs [--json <file>] [--keep]");
        return 0;
    }
    let ran = sb_rt::run(async move { rehearsal(&tools, &args).await });
    let end = match ran {
        Ok(Ok(outcome)) => {
            out(&outcome.report);
            outcome.end
        }
        Ok(Err(message)) => Err(message),
        Err(e) => Err(e.to_string()),
    };
    end.unwrap_or_else(|message| {
        err(&uncaught(&message));
        1
    })
}
