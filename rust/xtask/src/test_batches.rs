//! `scripts/run-vitest-batches.mjs`: the whole vitest suite in batches, or one run with the
//! caller's arguments.

use std::path::Path;

use sb_js::json;

use crate::batch_policy::{Log, Outcome, failures_from_json_report, run_all_batches};
use crate::support::{Ctx, Failure, Result, command, mkdtemp, read_text};

const TARGET_FILES_PER_BATCH: usize = 40;
const BASE_ARGS: [&str; 2] = ["run", "--disableConsoleIntercept"];

fn relative(root: &Path, file: &str) -> String {
    let root = root.to_string_lossy().into_owned();
    sb_js::path::relative(&root, file, || root.clone())
}

/// The `.test.ts` files under `dir`, relative to the root. A symbolic link is neither file nor
/// directory, as a `Dirent` says.
pub fn collect_test_files(root: &Path, dir: &Path) -> Result<Vec<String>> {
    let entries =
        std::fs::read_dir(dir).map_err(|e| Failure(format!("{e}, scandir '{}'", dir.display())))?;
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() {
            files.extend(collect_test_files(root, &path)?);
        } else if kind.is_file() && entry.file_name().to_string_lossy().ends_with(".test.ts") {
            files.push(relative(root, &path.to_string_lossy()));
        }
    }
    Ok(files)
}

#[must_use]
pub fn partition_files(files: &[String]) -> Vec<Vec<String>> {
    let count = files.len().div_ceil(TARGET_FILES_PER_BATCH).max(1);
    let mut batches = vec![Vec::new(); count];
    for (index, file) in files.iter().enumerate() {
        if let Some(batch) = batches.get_mut(index % count) {
            batch.push(file.clone());
        }
    }
    batches.retain(|b| !b.is_empty());
    batches
}

fn signal_name(signal: i32) -> String {
    match signal {
        1 => "SIGHUP".to_owned(),
        2 => "SIGINT".to_owned(),
        3 => "SIGQUIT".to_owned(),
        4 => "SIGILL".to_owned(),
        6 => "SIGABRT".to_owned(),
        8 => "SIGFPE".to_owned(),
        9 => "SIGKILL".to_owned(),
        11 => "SIGSEGV".to_owned(),
        13 => "SIGPIPE".to_owned(),
        14 => "SIGALRM".to_owned(),
        15 => "SIGTERM".to_owned(),
        other => other.to_string(),
    }
}

#[cfg(unix)]
fn signal_of(status: std::process::ExitStatus) -> Option<i32> {
    std::os::unix::process::ExitStatusExt::signal(&status)
}

#[cfg(not(unix))]
fn signal_of(_: std::process::ExitStatus) -> Option<i32> {
    None
}

/// One vitest run with the terminal's own streams.
fn run_vitest(ctx: &Ctx<'_>, args: &[String]) -> std::result::Result<i32, String> {
    let cli = ctx.root.join("node_modules/vitest/vitest.mjs");
    let status = command("node", &ctx.env)
        .arg(cli)
        .args(args)
        .current_dir(&ctx.root)
        .status()
        .map_err(|e| format!("spawn node: {e}"))?;
    if let Some(signal) = signal_of(status) {
        return Err(format!("vitest exited via signal {}", signal_name(signal)));
    }
    Ok(status.code().unwrap_or(1))
}

/// One batch, with vitest's JSON report written beside the normal output.
fn run_batch(
    ctx: &Ctx<'_>,
    batch: &[String],
    report_dir: &Path,
    number: usize,
) -> std::result::Result<Outcome, String> {
    let report = report_dir.join(format!("batch-{number}.json"));
    let mut args: Vec<String> = BASE_ARGS.iter().map(|s| (*s).to_owned()).collect();
    args.push("--reporter=default".to_owned());
    args.push("--reporter=json".to_owned());
    args.push(format!("--outputFile.json={}", report.display()));
    args.extend_from_slice(batch);
    let exit_code = run_vitest(ctx, &args)?;
    let mut outcome = Outcome::from(exit_code);
    if exit_code != 0
        && let Some(parsed) = read_text(&report).ok().and_then(|t| json::parse(&t).ok())
    {
        outcome.failures = failures_from_json_report(&parsed, |file| relative(&ctx.root, file));
    }
    Ok(outcome)
}

pub fn main(ctx: &mut Ctx<'_>, forwarded: &[String]) -> Result<i32> {
    // The largest heap for a large suite, set here so that it works where `VAR=val cmd` does not.
    let options = ctx.var("NODE_OPTIONS");
    if !options
        .as_deref()
        .is_some_and(|o| o.contains("--max-old-space-size"))
    {
        let joined = [options.as_deref(), Some("--max-old-space-size=8192")]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        ctx.env.insert("NODE_OPTIONS".into(), joined.into());
    }
    if !forwarded.is_empty() {
        let mut args: Vec<String> = BASE_ARGS.iter().map(|s| (*s).to_owned()).collect();
        args.extend_from_slice(forwarded);
        return run_vitest(ctx, &args).map_err(Failure);
    }
    let root = ctx.root.clone();
    let mut files = collect_test_files(&root, &root.join("src"))?;
    // tests/ may not exist.
    files.extend(collect_test_files(&root, &root.join("tests")).unwrap_or_default());
    files.sort_by(|a, b| sb_js::cmp16(a, b));
    let batches = partition_files(&files);

    // Every batch runs; a failure is reported at the end, not by stopping early.
    let report_dir = mkdtemp(&ctx.env, "strada-vitest-batches-")?;
    let mut number = 0;
    let shared: &Ctx<'_> = ctx;
    let code = run_all_batches(
        &batches,
        |batch| {
            number += 1;
            run_batch(shared, batch, &report_dir, number)
        },
        &mut Terminal,
    );
    let _ = std::fs::remove_dir_all(&report_dir);
    Ok(code)
}

/// The policy's lines, on the same terminal the children write to.
struct Terminal;

impl Log for Terminal {
    fn log(&mut self, line: &str) {
        println!("{line}");
        let _ = std::io::Write::flush(&mut std::io::stdout());
    }
    fn error(&mut self, line: &str) {
        eprintln!("{line}");
    }
}
