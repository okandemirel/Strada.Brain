//! `scripts/ci/dist-build.mjs`: the "build dist/" gate. A few tests run the compiled output; this
//! builds it when one of them will run and dist/ is missing or stale.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Instant, UNIX_EPOCH};

use sb_js::json::{self, Value};

use crate::fix_guarded::rounded_seconds;
use crate::support::{Ctx, Env, Failure, Result, command, matches, re, read_text};

pub const NAME: &str = "build dist/";

/// How a test says it reads the compiled dist/: the message it fails with.
pub const READS_BUILD: &str = r"\\?`npm run build\\?` before this test";

fn to_posix(root: &Path, file: &Path) -> String {
    file.strip_prefix(root)
        .unwrap_or(file)
        .to_string_lossy()
        .replace(std::path::MAIN_SEPARATOR, "/")
}

/// Every file under `dir`, dot entries, node_modules and links left out.
fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => walk(&entry.path(), found),
            Ok(kind) if kind.is_file() => found.push(entry.path()),
            _ => {}
        }
    }
}

/// Every test file vitest's include holds, repository-relative and sorted.
#[must_use]
pub fn test_files(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for top in ["src", "tests"] {
        walk(&root.join(top), &mut found);
    }
    let mut files: Vec<String> = found
        .iter()
        .filter(|f| f.to_string_lossy().ends_with(".test.ts"))
        .map(|f| to_posix(root, f))
        .collect();
    files.sort_by(|a, b| sb_js::cmp16(a, b));
    files
}

/// The test files that say they read dist/.
pub fn tests_that_read_build(root: &Path) -> Result<Vec<String>> {
    let mut marker = re(READS_BUILD, "");
    let mut readers = Vec::new();
    for file in test_files(root) {
        if matches(&mut marker, &read_text(&root.join(&file))?) {
            readers.push(file);
        }
    }
    Ok(readers)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Missing,
    Stale,
    Fresh,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Freshness {
    pub state: State,
    pub why: String,
}

/// `statSync(file).mtimeMs`.
fn mtime_ms(file: &Path) -> std::io::Result<f64> {
    let time = std::fs::metadata(file)?.modified()?;
    Ok(match time.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs_f64() * 1000.0,
        Err(e) => -e.duration().as_secs_f64() * 1000.0,
    })
}

/// dist/ against tsconfig.json and every non-test file under src/: `npm run build` empties dist/
/// first, so its oldest file marks when the last build began.
pub fn dist_freshness(root: &Path) -> Result<Freshness> {
    let mut built = Vec::new();
    walk(&root.join("dist"), &mut built);
    let mut built_at = f64::INFINITY;
    for file in &built {
        built_at = built_at.min(mtime_ms(file)?);
    }
    if built_at == f64::INFINITY {
        return Ok(Freshness {
            state: State::Missing,
            why: "dist/ is missing".to_owned(),
        });
    }
    let mut inputs = vec![root.join("tsconfig.json")];
    walk(&root.join("src"), &mut inputs);
    let mut newest: Option<(&PathBuf, f64)> = None;
    for file in &inputs {
        if file.to_string_lossy().ends_with(".test.ts") {
            continue;
        }
        let Ok(at) = mtime_ms(file) else {
            continue;
        };
        if newest.is_none_or(|(_, best)| at > best) {
            newest = Some((file, at));
        }
    }
    Ok(match newest {
        Some((file, at)) if at > built_at => Freshness {
            state: State::Stale,
            why: format!("{} changed after dist/ was built", to_posix(root, file)),
        },
        _ => Freshness {
            state: State::Fresh,
            why: "dist/ is up to date (built after the newest src/ change)".to_owned(),
        },
    })
}

/// Vitest's own `related` choice, asked of vitest. The last line of output holds the answer.
const RELATED: &str = r##"
import path from "node:path";
const { root, changed, candidates } = JSON.parse(process.argv[1]);
let answer;
try {
  const { createVitest } = await import("vitest/node");
  const ctx = await createVitest("test", { root, related: changed.map((file) => path.resolve(root, file)), watch: false, run: true }, {}, {});
  try {
    const specs = await ctx.getRelevantTestSpecifications(candidates);
    answer = { files: [...new Set(specs.map((spec) => path.relative(root, spec.moduleId).split(path.sep).join("/")))].sort() };
  } finally {
    await ctx.close();
  }
} catch (error) {
  answer = { error: error instanceof Error ? error.message : String(error) };
}
process.stdout.write(`\n${JSON.stringify(answer)}\n`, () => process.exit(0));
"##;

/// Which of `candidates` vitest's `related` selects for the `changed` files.
pub fn vitest_related(
    root: &Path,
    env: &Env,
    changed: &[String],
    candidates: &[String],
) -> std::result::Result<Vec<String>, String> {
    // An empty filter list means "every test file" to vitest, not "none".
    if candidates.is_empty() || changed.is_empty() {
        return Ok(Vec::new());
    }
    let list = |items: &[String]| {
        Value::Array(
            items
                .iter()
                .map(|s| Value::String(s.as_str().into()))
                .collect(),
        )
    };
    let mut ask = json::Object::new();
    ask.insert(
        "root",
        Value::String(root.to_string_lossy().as_ref().into()),
    );
    ask.insert("changed", list(changed));
    ask.insert("candidates", list(candidates));
    let ask = json::stringify(&Value::Object(ask)).map_err(|e| e.to_string())?;
    let output = command("node", env)
        .args(["--input-type=module", "-e", RELATED, "--", &ask])
        .current_dir(root)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("spawn node: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let answer = stdout
        .lines()
        .rev()
        .find(|l| !l.is_empty())
        .and_then(|l| json::parse(l).ok())
        .ok_or_else(|| String::from_utf8_lossy(&output.stderr).into_owned())?;
    let text = |v: &Value| v.as_str().map(sb_js::JsString::to_string_lossy);
    if let Some(error) = answer.get("error").and_then(text) {
        return Err(error);
    }
    Ok(answer
        .get("files")
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(text)
        .collect())
}

/// Runs `npm run build` as CI's backend-only jobs do, and says how it went.
pub fn build(ctx: &mut Ctx<'_>, root: &Path, npm: &str) -> bool {
    let started = Instant::now();
    let mut env = ctx.env.clone();
    env.insert("STRADA_ALLOW_PORTAL_BUILD_FAILURE".into(), "1".into());
    let result = command(npm, &env)
        .args(["run", "build"])
        .current_dir(root)
        .stdin(Stdio::null())
        .output();
    let seconds = rounded_seconds(started);
    let (output, cause) = match result {
        Ok(r) => {
            let mut output = String::from_utf8_lossy(&r.stdout).into_owned();
            output.push_str(&String::from_utf8_lossy(&r.stderr));
            let cause = (!r.status.success()).then(|| match r.status.code() {
                Some(code) => format!("exit {code}"),
                None => format!("exit {}", signal_text(r.status)),
            });
            (output, cause)
        }
        Err(e) => (String::new(), Some(format!("spawnSync {npm}: {e}"))),
    };
    if let Some(cause) = cause {
        let _ = ctx.out.write_all(output.as_bytes());
        ctx.log(&format!(
            "  npm run build FAILED ({cause}) after {seconds}s: the tests that read dist/ would run against no build"
        ));
        return false;
    }
    let portal = if matches(&mut re("Portal (build|copy) FAILED", ""), &output) {
        "backend only: the web portal did not build here, and no test that reads dist/ needs it"
    } else {
        "backend and web portal"
    };
    ctx.log(&format!(
        "  built dist/ with npm run build in {seconds}s ({portal})"
    ));
    true
}

#[cfg(unix)]
fn signal_text(status: std::process::ExitStatus) -> String {
    match std::os::unix::process::ExitStatusExt::signal(&status) {
        Some(9) => "SIGKILL".to_owned(),
        Some(15) => "SIGTERM".to_owned(),
        Some(2) => "SIGINT".to_owned(),
        Some(6) => "SIGABRT".to_owned(),
        Some(11) => "SIGSEGV".to_owned(),
        other => other.map_or_else(|| "null".to_owned(), |n| n.to_string()),
    }
}

#[cfg(not(unix))]
fn signal_text(_: std::process::ExitStatus) -> String {
    "null".to_owned()
}

#[derive(Debug, PartialEq, Eq)]
pub enum Gate {
    Skip(String),
    Run(String),
}

/// Who says which readers the changed files select.
pub type Related<'a> =
    dyn FnMut(&Path, &[String], &[String]) -> std::result::Result<Vec<String>, String> + 'a;

/// The gate: skipped with the reason, or to be run (`build`).
pub fn dist_build_gate(
    root: &Path,
    detectors: &[&str],
    changed_src: &[String],
    related: &mut Related<'_>,
) -> Result<Gate> {
    if !root.is_dir() {
        return Err(Failure(format!("no such directory: {}", root.display())));
    }
    let readers = tests_that_read_build(root)?;
    let mut selected: Vec<String> = readers
        .iter()
        .filter(|f| detectors.contains(&f.as_str()))
        .cloned()
        .collect();
    let mut note = String::new();
    if !changed_src.is_empty() && !readers.is_empty() {
        match related(root, changed_src, &readers) {
            Ok(more) => {
                for file in more {
                    if !selected.contains(&file) {
                        selected.push(file);
                    }
                }
            }
            // Not knowing which tests will run is no reason to skip the build.
            Err(error) => {
                selected.clone_from(&readers);
                note = format!(
                    " (vitest could not say which are related, so all are assumed: {error})"
                );
            }
        }
    }
    if selected.is_empty() {
        return Ok(Gate::Skip(format!(
            "no selected test reads dist/ ({} test file(s) in the repo do)",
            readers.len()
        )));
    }
    let s = if selected.len() == 1 { "s" } else { "" };
    let readers_line = format!("{} read{s} it{note}", selected.join(", "));
    let freshness = dist_freshness(root)?;
    Ok(if freshness.state == State::Fresh {
        Gate::Skip(format!("{}; {readers_line}", freshness.why))
    } else {
        Gate::Run(format!("{}, and {readers_line}", freshness.why))
    })
}
