//! `agents/review/codex-second-opinion.ts`: an independent second opinion through the Codex CLI
//! (`codex exec`, read-only sandbox, ephemeral). A review that did not happen is reported as
//! such, never blended into a pass.

use sb_js::js_join as joined;
use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::number::{number_to_string, round};
use sb_js::{JsString, trim};
use sb_proc::host::{
    ChildEnv, ChildEvent, Host, SpawnOptions, Stdio, refused_argument, spawn, win32_dirname,
    win32_join,
};
use sb_rt::{Task, date_now, set_timeout};

use crate::common::cli_process::{SpawnSync, SyncOptions, SyncStdio};
use crate::re;

pub const DEFAULT_CODEX_MODEL: &str = "gpt-6-astra";

#[derive(Clone, Debug, PartialEq)]
pub struct SecondOpinion {
    pub ok: bool,
    pub model: String,
    pub text: JsString,
    pub ms: f64,
    pub error: Option<JsString>,
}

#[derive(Clone, Debug, Default)]
pub struct CodexRunOptions {
    pub project_root: String,
    pub prompt: JsString,
    pub timeout_ms: Option<f64>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// How one spawn of the CLI ended.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CodexRun {
    pub code: Option<i64>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CodexSpawnOptions {
    pub cwd: String,
    pub timeout_ms: f64,
}

pub type CodexSpawn =
    Rc<dyn Fn(Vec<JsString>, CodexSpawnOptions) -> Task<Result<CodexRun, AppError>>>;

/// How to start the Codex CLI: an executable and the arguments that precede ours.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodexCommand {
    pub command: String,
    pub prefix_args: Vec<String>,
}

fn bare(command: &str) -> CodexCommand {
    CodexCommand {
        command: command.to_owned(),
        prefix_args: Vec::new(),
    }
}

/// First match for `name` on PATH (fixed-argv `where`, no shell).
pub fn locate_on_windows_path(spawn_sync: &dyn SpawnSync, name: &str) -> Option<String> {
    let located = spawn_sync
        .spawn_sync(
            "where",
            &[name],
            SyncOptions {
                stdio: SyncStdio::Pipe,
                utf8: true,
                shell: None,
                timeout: 5000.0,
            },
        )
        .ok()?;
    if located.status != Some(0) {
        return None;
    }
    let stdout = located.stdout?;
    let first = stdout.split('\n').next().unwrap_or("");
    let first = trim(first.strip_suffix('\r').unwrap_or(first));
    (!first.is_empty()).then(|| first.to_owned())
}

/// The Codex CLI, startable without a shell. On Windows a native `codex.exe` when there is one,
/// otherwise the script the npm shim runs, with this Node.
pub fn resolve_codex_command(
    host: &dyn Host,
    locate: &dyn Fn(&str) -> Option<String>,
) -> CodexCommand {
    if host.platform() != "win32" {
        return bare("codex");
    }
    if let Some(exe) = locate("codex.exe") {
        return bare(&exe);
    }
    if let Some(shim) = locate("codex.cmd") {
        let script = win32_join(&[
            &win32_dirname(&shim),
            "node_modules",
            "@openai",
            "codex",
            "bin",
            "codex.js",
        ]);
        if host.exists(&script) {
            return CodexCommand {
                command: host.exec_path(),
                prefix_args: vec![script],
            };
        }
    }
    // Nothing better found: the spawn fails, and the review says it could not run.
    bare("codex")
}

#[derive(Default)]
struct Output {
    stdout: String,
    stderr: String,
}

impl Output {
    fn run(&self, code: Option<i64>, timed_out: bool) -> CodexRun {
        CodexRun {
            code,
            stdout: self.stdout.clone(),
            stderr: self.stderr.clone(),
            timed_out,
        }
    }
}

/// Spawns the CLI in its own process group and settles at the deadline no matter what: the whole
/// group is killed and the timer itself answers with the output that had arrived.
pub fn make_codex_spawn(
    command: Option<&str>,
    host: Rc<dyn Host>,
    spawn_sync: Rc<dyn SpawnSync>,
) -> CodexSpawn {
    // Resolved on first use: on Windows it asks PATH.
    let resolved: RefCell<Option<CodexCommand>> =
        RefCell::new(command.filter(|c| !c.is_empty()).map(bare));
    Rc::new(move |args, options| {
        let task: Task<Result<CodexRun, AppError>> = Task::pending();
        let known = resolved.borrow().clone();
        let resolved_now = known.unwrap_or_else(|| {
            resolve_codex_command(host.as_ref(), &|name| {
                locate_on_windows_path(spawn_sync.as_ref(), name)
            })
        });
        *resolved.borrow_mut() = Some(resolved_now.clone());

        // Node looks at the command first, then at every argument, the script's path included.
        let mut full: Vec<JsString> = resolved_now
            .prefix_args
            .iter()
            .map(|arg| arg.as_str().into())
            .collect();
        full.extend(args);
        if !resolved_now.command.contains('\0')
            && let Some(error) = refused_argument(&full)
        {
            task.settle(Err(AppError::new(error.to_string())));
            return task;
        }
        let full: Vec<String> = full.iter().map(JsString::to_string_lossy).collect();

        let output = Rc::new(RefCell::new(Output::default()));
        let timer = Rc::new(RefCell::new(None::<sb_rt::TimerHandle>));
        let listener = {
            let (output, timer, task) = (output.clone(), timer.clone(), task.clone());
            Rc::new(move |event: ChildEvent| {
                let settle = |run: CodexRun| {
                    if task.is_settled() {
                        return;
                    }
                    if let Some(timer) = timer.borrow_mut().take() {
                        timer.clear();
                    }
                    task.settle(Ok(run));
                };
                match event {
                    ChildEvent::Stdout(bytes) => output
                        .borrow_mut()
                        .stdout
                        .push_str(&String::from_utf8_lossy(&bytes)),
                    ChildEvent::Stderr(bytes) => output
                        .borrow_mut()
                        .stderr
                        .push_str(&String::from_utf8_lossy(&bytes)),
                    ChildEvent::Error(error) => {
                        let mut run = output.borrow().run(None, false);
                        run.stderr = format!("{}\n{error}", run.stderr);
                        settle(run);
                    }
                    ChildEvent::Close(status) => {
                        let run = output.borrow().run(status.code, false);
                        settle(run);
                    }
                    _ => {}
                }
            })
        };
        let posix = host.platform() != "win32";
        let child = match spawn(
            host.as_ref(),
            &resolved_now.command,
            &full,
            SpawnOptions {
                cwd: Some(options.cwd),
                env: ChildEnv::Inherit,
                detached: posix,
                windows_hide: false,
                stdio: Stdio::Output,
            },
            listener,
        ) {
            Ok(child) => child,
            Err(error) => {
                task.settle(Err(AppError::new(error.to_string())));
                return task;
            }
        };
        let handle = {
            let (host, task) = (host.clone(), task.clone());
            set_timeout(options.timeout_ms, move || {
                match child.pid() {
                    // A group already gone is no error, and nothing else is tried.
                    Some(pid) if posix => {
                        host.kill(-f64::from(pid), "SIGKILL");
                    }
                    _ => {
                        child.kill("SIGKILL");
                    }
                }
                child.destroy_output();
                let run = output.borrow().run(None, true);
                task.settle(Ok(run));
            })
        };
        *timer.borrow_mut() = Some(handle);
        task
    })
}

fn env_or(host: &dyn Host, name: &str, fallback: &str) -> String {
    host.env()
        .into_iter()
        .find(|(key, _)| key == name)
        .map_or_else(|| fallback.to_owned(), |(_, value)| value)
}

pub fn codex_model(host: &dyn Host) -> String {
    env_or(host, "STRADA_CODEX_MODEL", DEFAULT_CODEX_MODEL)
}

pub fn codex_effort(host: &dyn Host) -> String {
    env_or(host, "STRADA_CODEX_EFFORT", "high")
}

re::fixed!(FIGURES_ONLY, r"^[\d.,\s]*$", "");
re::fixed!(TOKENS_USED, r"^tokens used\b", "i");
re::fixed!(
    VERDICT_LINE,
    r"^\s*VERDICT:\s*(NOT DELIVERABLE|DELIVERABLE)\b",
    "m"
);
re::fixed!(VERDICT_ASKED, r"VERDICT:", "");
re::fixed!(SPACE_RUN, r"\s+", "g");

fn matches(re: &sb_js::jsre::RegExp, units: &[u16]) -> bool {
    re.clone().try_test(units).unwrap_or(false)
}

/// The output with a trailing "tokens used" footer removed; only a footer at the very end is
/// transport framing.
pub fn extract_codex_answer(stdout: &str) -> String {
    let lines: Vec<&str> = stdout.split('\n').collect();
    let mut end = lines.len();
    let line = |end: usize| lines.get(end - 1).copied().unwrap_or("");
    while end > 0 && matches(&FIGURES_ONLY, &re::units(line(end))) {
        end -= 1;
    }
    if end > 0 && matches(&TOKENS_USED, &re::units(trim(line(end)))) {
        end -= 1;
    }
    trim(&lines.get(..end).unwrap_or_default().join("\n")).to_owned()
}

/// Whether a prompt that asked for a VERDICT line got one.
pub fn has_verdict(text: &str) -> bool {
    matches(&VERDICT_LINE, &re::units(text))
}

/// `text.replace(/\s+/g, " ")`.
fn one_spaced(text: &JsString) -> JsString {
    let mut re = SPACE_RUN.clone();
    sb_js::jsre::replace_all(text.units(), &mut re, &[u16::from(b' ')])
        .map_or_else(|_| text.clone(), JsString::from_units)
}

/// `os.tmpdir()`.
fn tmpdir(host: &dyn Host) -> String {
    let env = host.env();
    if cfg!(windows) {
        // `process.env` takes a name without its case there.
        return sb_log::node_process::windows_tmpdir(|name| {
            env.iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.clone())
        });
    }
    let dir = ["TMPDIR", "TMP", "TEMP"]
        .iter()
        .find_map(|name| {
            env.iter()
                .find(|(key, value)| key == name && !value.is_empty())
                .map(|(_, value)| value.clone())
        })
        .unwrap_or_else(|| "/tmp".to_owned());
    match dir.strip_suffix('/') {
        Some(cut) if !cut.is_empty() => cut.to_owned(),
        _ => dir,
    }
}

/// `mkdtempSync(prefix)`: a new directory only its owner reads.
fn mkdtemp(prefix: &str) -> Option<String> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    for _ in 0..8 {
        let random = crate::agents::providers::uuid::random_uuid().ok()?;
        let path = format!("{prefix}{}", random.get(..6)?);
        match builder.create(&path) {
            Ok(()) => return Some(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return None,
        }
    }
    None
}

pub async fn run_codex_second_opinion(
    options: CodexRunOptions,
    spawn_impl: CodexSpawn,
    host: Rc<dyn Host>,
) -> SecondOpinion {
    let model = options
        .model
        .clone()
        .unwrap_or_else(|| codex_model(host.as_ref()));
    let effort = options
        .effort
        .clone()
        .unwrap_or_else(|| codex_effort(host.as_ref()));
    let started = date_now();
    // The final message goes to a file of its own (`-o`); stdout is the fallback.
    let scratch = mkdtemp(&sb_js::path::join(&[
        &tmpdir(host.as_ref()),
        "strada-codex-",
    ]));
    let last_message = scratch
        .as_ref()
        .map(|dir| sb_js::path::join(&[dir, "last-message.md"]));
    let effort = format!("model_reasoning_effort={effort}");
    let mut args: Vec<JsString> = [
        "exec",
        "-m",
        &model,
        "-c",
        &effort,
        "-s",
        "read-only",
        "--skip-git-repo-check",
        "--ephemeral",
        "-C",
        &options.project_root,
    ]
    .into_iter()
    .map(JsString::from)
    .collect();
    if let Some(path) = &last_message {
        args.push("-o".into());
        args.push(path.as_str().into());
    }
    // End of options: a prompt that starts with "-" is still the prompt.
    args.push("--".into());
    args.push(options.prompt.clone());

    let ran = spawn_impl(
        args,
        CodexSpawnOptions {
            cwd: options.project_root.clone(),
            timeout_ms: options.timeout_ms.unwrap_or(15.0 * 60_000.0),
        },
    )
    .await;
    let opinion = judge(
        ran,
        &options.prompt,
        model,
        started,
        last_message.as_deref(),
    );
    if let Some(dir) = scratch {
        let _ = std::fs::remove_dir_all(dir);
    }
    opinion
}

fn judge(
    ran: Result<CodexRun, AppError>,
    prompt: &JsString,
    model: String,
    started: f64,
    last_message: Option<&str>,
) -> SecondOpinion {
    let ms = date_now() - started;
    let failed = |error: JsString, model: String| SecondOpinion {
        ok: false,
        model,
        text: JsString::default(),
        ms,
        error: Some(error),
    };
    let run = match ran {
        Ok(run) => run,
        Err(error) => return failed(error.message.as_str().into(), model),
    };
    if run.timed_out {
        let error = format!(
            "codex timed out after {}s",
            number_to_string(round(ms / 1000.0))
        );
        return failed(error.as_str().into(), model);
    }
    if run.code != Some(0) {
        let said = if run.stderr.is_empty() {
            &run.stdout
        } else {
            &run.stderr
        };
        let said = JsString::from(trim(said));
        let tail = said.slice(-300, None);
        let code = run
            .code
            .map_or_else(|| "null".to_owned(), |c| c.to_string());
        let mut error = JsString::from(format!("codex exited {code}: ").as_str());
        error.push(&tail);
        return failed(error, model);
    }
    let mut text = last_message
        .and_then(|path| std::fs::read(path).ok())
        .map(|bytes| trim(&String::from_utf8_lossy(&bytes)).to_owned())
        .unwrap_or_default();
    if text.is_empty() {
        text = extract_codex_answer(&run.stdout);
    }
    if text.is_empty() {
        return failed("codex returned no answer".into(), model);
    }
    if matches(&VERDICT_ASKED, prompt.units()) && !has_verdict(&text) {
        let head = JsString::from(text.as_str()).slice(0, Some(120));
        let mut error = JsString::from("codex returned no VERDICT line (got: ");
        error.push(&one_spaced(&head));
        error.push_str("…)");
        return failed(error, model);
    }
    SecondOpinion {
        ok: true,
        model,
        text: text.as_str().into(),
        ms,
        error: None,
    }
}

/// How much of a GDD that is not in the project the review prompt quotes.
pub const REVIEW_GDD_QUOTE_CHARS: usize = 16_000;

/// The most of the GDD rows and their checks the review prompt carries, in UTF-8 bytes.
pub const REVIEW_ROWS_MAX_CHARS: usize = 60_000;

/// The whole prompt on Windows, in UTF-16 units of the command line.
pub const WINDOWS_REVIEW_PROMPT_MAX_CHARS: usize = 30_000;

/// The whole prompt elsewhere, in UTF-8 bytes: Linux caps one argument at 128 KiB.
pub const POSIX_REVIEW_PROMPT_MAX_BYTES: usize = 120_000;

/// A GDD row the build system holds the game to.
#[derive(Clone, Debug, Default)]
pub struct ReviewRow {
    pub rid: JsString,
    pub label: Option<JsString>,
    /// "§3.2", or the heading it sits under.
    pub r#where: JsString,
    /// The GDD's own words.
    pub text: JsString,
    /// The full name of its current system-written test, when it has one.
    pub test: Option<JsString>,
}

/// A system-written acceptance file, as stored.
#[derive(Clone, Debug, Default)]
pub struct ReviewCheckFile {
    pub path: JsString,
    pub source: JsString,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateMode {
    Shadow,
    On,
}

/// What the scope gate did with a review's findings tail.
#[derive(Clone, Debug, Default)]
pub struct ReviewGateSummary {
    pub reopened: Vec<JsString>,
    pub added: Vec<JsString>,
    pub disclosed: Vec<JsString>,
    /// Shadow records what the findings would hold and decides nothing.
    pub mode: Option<GateMode>,
}

#[derive(Clone, Debug, Default)]
pub struct DeliveryReview {
    pub gdd_path: Option<JsString>,
    pub gdd_text: Option<JsString>,
    pub measurements: Vec<JsString>,
    pub ladder: Vec<JsString>,
    /// With rows, the prompt also asks for a findings tail the gate reads.
    pub rows: Option<Vec<ReviewRow>>,
    pub checks: Option<Vec<ReviewCheckFile>>,
    /// Absent: `process.platform`.
    pub platform: Option<String>,
}

/// The parts, one after the other.
fn cat(parts: &[&[u16]]) -> JsString {
    JsString::from_units(parts.concat())
}

fn units(text: &str) -> Vec<u16> {
    re::units(text)
}

fn texts(lines: &[&str]) -> Vec<JsString> {
    lines.iter().map(|line| JsString::from(*line)).collect()
}

/// Where the reviewer finds the GDD: its path, or, when no file holds it, its text.
fn review_gdd_lines(path: Option<&JsString>, text: Option<&JsString>) -> Vec<JsString> {
    if let Some(path) = path {
        return vec![cat(&[&units("GDD: "), path.units(), &units(" — read it.")])];
    }
    let not_here = "GDD: not saved in this project — do not look for one there: a design document you find in the project is another document.";
    let Some(text) = text else {
        return vec![JsString::from(
            format!(
                "{not_here} No text of it was handed over; judge against the measurements below."
            )
            .as_str(),
        )];
    };
    let length = text.units().len();
    let cut = if length > REVIEW_GDD_QUOTE_CHARS {
        format!(
            " (the first {REVIEW_GDD_QUOTE_CHARS} of {length} characters; the rest is not quoted)"
        )
    } else {
        String::new()
    };
    vec![
        JsString::from(format!("{not_here} Its text{cut}:").as_str()),
        "<gdd>".into(),
        text.slice(0, Some(REVIEW_GDD_QUOTE_CHARS as i64)),
        "</gdd>".into(),
    ]
}

/// A line's share of the argument on Linux: its UTF-8 bytes and the newline.
fn utf8_line_size(line: &JsString) -> i64 {
    Vec::from(line.to_string_lossy()).len() as i64 + 1
}

/// A line's share of a Windows command line: each `"` and the backslashes before it are escaped.
fn windows_line_size(line: &JsString) -> i64 {
    let mut size = line.units().len() as i64 + 1;
    let mut backslashes = 0;
    for &unit in line.units() {
        if unit == u16::from(b'"') {
            size += backslashes + 1;
        }
        backslashes = if unit == u16::from(b'\\') {
            backslashes + 1
        } else {
            0
        };
    }
    size
}

/// One line of at most `max` units.
fn flat(text: &JsString, max: usize) -> JsString {
    let one = one_spaced(text);
    let one = JsString::from_units(sb_js::trim_units(one.units()).to_vec());
    if one.units().len() > max {
        let mut cut = one.slice(0, Some(max as i64 - 1));
        cut.push_str("…");
        cut
    } else {
        one
    }
}

struct SectionCap {
    max: i64,
    size: fn(&JsString) -> i64,
}

struct Section<'a> {
    caps: &'a [SectionCap],
    used: Vec<i64>,
    out: Vec<JsString>,
}

impl Section<'_> {
    fn fits(&mut self, lines: &[JsString]) -> bool {
        let sizes: Vec<i64> = self
            .caps
            .iter()
            .map(|cap| lines.iter().map(cap.size).sum())
            .collect();
        // 120 is room for the closing "not shown" count, which is written past the caps.
        let over = sizes
            .iter()
            .zip(&self.used)
            .zip(self.caps)
            .any(|((size, used), cap)| used + size > cap.max - 120);
        if over {
            return false;
        }
        for (used, size) in self.used.iter_mut().zip(sizes) {
            *used += size;
        }
        self.out.extend_from_slice(lines);
        true
    }
}

fn row_line(row: &ReviewRow) -> JsString {
    let label = match &row.label {
        Some(label) if !label.units().is_empty() => {
            cat(&[&units(" ["), label.units(), &units("]")])
        }
        _ => JsString::default(),
    };
    let test = match &row.test {
        Some(test) if !test.units().is_empty() => cat(&[&units(" — test "), test.units()]),
        _ => JsString::default(),
    };
    cat(&[
        &units("- "),
        row.rid.units(),
        label.units(),
        &units(" ("),
        flat(&row.r#where, 60).units(),
        &units("): \""),
        flat(&row.text, 240).units(),
        &units("\""),
        test.units(),
    ])
}

/// The rows and the checks within every cap: rows with a test, the test files, then the rows with
/// none. What does not fit is counted, never cut mid-file.
fn review_row_lines(
    rows: &[ReviewRow],
    checks: &[ReviewCheckFile],
    caps: &[SectionCap],
) -> Vec<JsString> {
    let mut section = Section {
        caps,
        used: vec![0; caps.len()],
        out: Vec::new(),
    };
    let mut rows_left = 0;
    let mut files_left = 0;
    let (tested, untested): (Vec<&ReviewRow>, Vec<&ReviewRow>) =
        rows.iter().partition(|row| row.test.is_some());
    if rows.is_empty() {
        section.fits(&texts(&["(no GDD row can block yet)"]));
    }
    if !tested.is_empty() {
        section.fits(&texts(&["Rows with a system-written check:"]));
    }
    for row in tested {
        if !section.fits(&[row_line(row)]) {
            rows_left += 1;
        }
    }
    if !checks.is_empty() {
        section.fits(&texts(&["The checks, as stored (system-owned under Assets/StradaAcceptance; each test's `// REQ <row id>` comment names its row):"]));
    }
    for file in checks {
        let open = cat(&[
            &units("<check-file path=\""),
            file.path.units(),
            &units("\">"),
        ]);
        if !section.fits(&[open, file.source.clone(), "</check-file>".into()]) {
            files_left += 1;
        }
    }
    if !untested.is_empty() {
        section.fits(&texts(&[
            "Rows with no check yet (already known: do not report them as missing):",
        ]));
    }
    for row in untested {
        if !section.fits(&[row_line(row)]) {
            rows_left += 1;
        }
    }
    if rows_left + files_left > 0 {
        section.out.push(
            format!(
                "({rows_left} row(s) and {files_left} check file(s) not shown: the prompt's size cap)"
            )
            .as_str()
            .into(),
        );
    }
    section.out
}

/// The delivery question, with the campaign's own measurements handed over.
pub fn delivery_review_prompt(params: &DeliveryReview, host_platform: &str) -> JsString {
    let listed = |line: &JsString| cat(&[&units("- "), line.units()]);
    let mut head = texts(&[
        "You are an independent, adversarial release reviewer for a Unity game built autonomously from a GDD.",
    ]);
    head.extend(review_gdd_lines(
        params.gdd_path.as_ref(),
        params.gdd_text.as_ref(),
    ));
    head.extend(texts(&[
        "The build system's own measurements of the tree as it stands:",
    ]));
    head.extend(params.measurements.iter().map(listed));
    head.extend(texts(&["Its milestone ladder:"]));
    head.extend(params.ladder.iter().map(listed));
    let shape = texts(&[
        "",
        "Inspect the project (scenes, prefabs, scripts, tests, art) read-only. Answer in this exact shape:",
        "VERDICT: DELIVERABLE | NOT DELIVERABLE",
        "BLOCKERS: numbered list, each with the file(s) and the GDD requirement it fails; 'none' if none",
        "DISAGREEMENTS: where the measurements above are wrong or misleading, with evidence; 'none' if none",
        "NEXT: the three most valuable concrete changes, each one sentence",
    ]);
    let close = texts(&["Be terse and specific. Do not restate the GDD."]);
    let Some(rows) = &params.rows else {
        return joined(&[head, shape, close].concat(), "\n");
    };

    let findings = texts(&[
        "FINDINGS: last, ONE JSON object on its own, with nothing after it:",
        "{\"weakChecks\":[{\"rid\":\"<row id>\",\"why\":\"<how the check passes on a game that does not do what its row says>\"}],\"missing\":[{\"gddQuote\":\"<the GDD's exact words, at least 20 characters>\",\"why\":\"<what the game lacks>\"}]}",
        "weakChecks: only checks shown above, named by their row id — a check that asserts a literal, reflects on types, or observes something other than its row. missing: only GDD rules the game does not meet that no row above states, quoted verbatim from the GDD; a paraphrase is discarded. Empty arrays when there is nothing. These findings can reopen a row or add one; they never close one.",
    ]);
    let intro = texts(&[
        "",
        "The GDD rows the build system holds this game to, and the acceptance checks it wrote for them:",
    ]);
    // The rows get what the rest of the one argument leaves; the 2 is its quotes, or its NUL.
    let windows = params.platform.as_deref().unwrap_or(host_platform) == "win32";
    let arg_size: fn(&JsString) -> i64 = if windows {
        windows_line_size
    } else {
        utf8_line_size
    };
    let fixed: i64 = 2 + [&head, &intro, &shape, &findings, &close]
        .into_iter()
        .flatten()
        .map(arg_size)
        .sum::<i64>();
    let whole = if windows {
        WINDOWS_REVIEW_PROMPT_MAX_CHARS
    } else {
        POSIX_REVIEW_PROMPT_MAX_BYTES
    };
    let caps = [
        SectionCap {
            max: REVIEW_ROWS_MAX_CHARS as i64,
            size: utf8_line_size,
        },
        SectionCap {
            max: (whole as i64 - fixed).max(0),
            size: arg_size,
        },
    ];
    let lines = review_row_lines(rows, params.checks.as_deref().unwrap_or(&[]), &caps);
    joined(&[head, intro, lines, shape, findings, close].concat(), "\n")
}

fn render_review_gate(gate: &ReviewGateSummary) -> Vec<JsString> {
    let head = if gate.mode == Some(GateMode::Shadow) {
        "**What the review's findings would change (scope gate in shadow: recorded in the rows, delivery not held):**"
    } else {
        "**What the review's findings changed:**"
    };
    let first = if gate.reopened.len() + gate.added.len() == 0 {
        format!("{head} nothing — no GDD row was reopened or added.")
    } else {
        format!(
            "{head} {} GDD row(s) reopened, {} added; each stays open until a system check of its own passes. The review never closes a row, and its VERDICT decides nothing.",
            gate.reopened.len(),
            gate.added.len()
        )
    };
    let mut lines = vec![JsString::from(first.as_str())];
    for (items, prefix, rest) in [
        (
            &gate.reopened,
            "- reopened, its check called weak: ",
            "reopened",
        ),
        (
            &gate.added,
            "- added from the GDD's own words, queued: ",
            "added",
        ),
    ] {
        for item in items.iter().take(8) {
            lines.push(cat(&[&units(prefix), item.units()]));
        }
        if items.len() > 8 {
            lines.push(
                format!("- …and {} more {rest}", items.len() - 8)
                    .as_str()
                    .into(),
            );
        }
    }
    if !gate.disclosed.is_empty() {
        let shown = gate.disclosed.len().min(6);
        let said = joined(&gate.disclosed[..shown], "; ");
        let more = if gate.disclosed.len() > 6 {
            format!(" (+{} more)", gate.disclosed.len() - 6)
        } else {
            String::new()
        };
        lines.push(cat(&[
            &units("- disclosed only, changed nothing: "),
            flat(&said, 600).units(),
            &units(&more),
        ]));
    }
    lines
}

/// The lines a delivery report says of its second opinion.
pub fn render_second_opinion(
    opinion: Option<&SecondOpinion>,
    gate: Option<&ReviewGateSummary>,
) -> Vec<JsString> {
    let Some(opinion) = opinion else {
        return texts(&["**Independent review:** not run."]);
    };
    if !opinion.ok {
        let unknown = JsString::from("unknown error");
        return vec![cat(&[
            &units(&format!(
                "**Independent review ({} via Codex):** UNAVAILABLE — ",
                opinion.model
            )),
            opinion.error.as_ref().unwrap_or(&unknown).units(),
            &units(". This delivery carries no second opinion."),
        ])];
    }
    let mut lines = vec![JsString::from(
        format!(
            "**Independent review ({} via Codex, read-only, {}s):**",
            opinion.model,
            number_to_string(round(opinion.ms / 1000.0))
        )
        .as_str(),
    )];
    for line in opinion.text.units().split(|&u| u == u16::from(b'\n')) {
        lines.push(if sb_js::trim_units(line).is_empty() {
            ">".into()
        } else {
            cat(&[&units("> "), line])
        });
    }
    if let Some(gate) = gate {
        lines.extend(render_review_gate(gate));
    }
    lines
}
