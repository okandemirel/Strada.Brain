//! `scripts/ci/check-fix-guarded.mjs`: a fix commit carries a test that turns red when the fix is
//! undone (docs/contracts/fix-needs-a-red-test.md).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::fix_cargo::{passed, run_tests};
use crate::rust_reader;
use crate::support::{
    Ctx, Env, Failure, Result, arg_value, command, fs_failure, matches, mkdtemp, re, spawn_failure,
};
pub use crate::test_integrity::trailer_block;
use crate::test_integrity::{is_test_path, trailer};

/// `fix:`, `fix(scope):`, `fix!:`, any case; never `fixup!` or `Fix the …`.
pub const FIX_SUBJECT: &str = r"^\s*fix\s*(?:\([^()\r\n]*\)\s*)?!?\s*:";
/// The explicit exemption: it needs a sentence a reviewer can check.
pub const UNGUARDED_TRAILER: &str = r"^Fix-Unguarded:[ \t]*\S.{9,}$";

const DOC: &str = r"(?:^docs\/|\.(?:md|mdx|txt)$)";
const CONFIG: &str = r"(?:\.(?:json|jsonc|ya?ml|toml|ini|lock|env\.example)$|(?:^|\/)[^/]*\.config\.[cm]?[jt]s$|(?:^|\/)\.[^/]+$|^\.github\/)";
const CODE: &str = r"\.(?:[cm]?[jt]sx?|sh)$";
/// Its own package with its own runner: the root vitest cannot run its tests.
const OTHER_PACKAGE: &str = r"^web-portal\/";
/// vitest.config.ts include, read in this repository.
const RUNNABLE_TEST: &str = r"^(?:src|tests)\/.+\.test\.ts$";
/// A Rust file of a package: what `cargo test` builds and runs.
const RUST_PACKAGE_FILE: &str = r"^rust\/(?:crates\/[^/]+|xtask)\/.+\.rs$";
/// A file of a package of the Rust workspace, which `cargo test` runs.
const RUNNABLE_RUST_TEST: &str = r"^rust\/(?:crates\/[^/]+|xtask)\/(?:src|tests)\/.+\.rs$";

#[must_use]
pub fn is_fix_subject(subject: &str) -> bool {
    matches(&mut re(FIX_SUBJECT, "i"), subject)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Test,
    Source,
    Doc,
    Config,
    Other,
}

impl Kind {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Kind::Test => "test",
            Kind::Source => "source",
            Kind::Doc => "doc",
            Kind::Config => "config",
            Kind::Other => "other",
        }
    }
}

#[must_use]
pub fn classify_path(file: &str) -> Kind {
    let rust = matches(&mut re(RUST_PACKAGE_FILE, ""), file);
    if is_test_path(file) || rust && rust_reader::is_test_file(file) {
        Kind::Test
    } else if matches(&mut re(DOC, "i"), file) {
        Kind::Doc
    } else if matches(&mut re(CONFIG, "i"), file) {
        Kind::Config
    } else if matches(&mut re(OTHER_PACKAGE, ""), file) {
        Kind::Other
    } else if matches(&mut re(CODE, ""), file) || rust {
        Kind::Source
    } else {
        Kind::Other
    }
}

#[must_use]
pub fn is_runnable_test(file: &str) -> bool {
    matches(&mut re(RUNNABLE_TEST, ""), file) || matches(&mut re(RUNNABLE_RUST_TEST, ""), file)
}

/// The script that asks TypeScript itself what a source text emits: file name as its argument,
/// text on stdin.
const TRANSPILE: &str = r#"
const ts = (await import("typescript")).default;
const chunks = [];
for await (const chunk of process.stdin) chunks.push(chunk);
try {
  const out = ts.transpileModule(Buffer.concat(chunks).toString("utf8"), {
    fileName: process.argv[1],
    compilerOptions: { target: ts.ScriptTarget.ESNext, module: ts.ModuleKind.ESNext, removeComments: true, jsx: ts.JsxEmit.Preserve },
  }).outputText;
  process.stdout.write(out.replace(/^export \{\};$/gm, "").trim());
} catch (error) {
  process.stderr.write(error.message);
  process.exitCode = 1;
}
"#;

/// The JavaScript a source text compiles to, without comments. `root` holds the node_modules that
/// TypeScript comes from.
pub fn emitted_code(root: &Path, env: &Env, text: Option<&str>, file: &str) -> Result<String> {
    let Some(text) = text else {
        return Ok(String::new());
    };
    if !matches(&mut re(r"\.[cm]?[jt]sx?$", ""), file) {
        return Ok(text.to_owned());
    }
    let mut child = command("node", env)
        .args(["--input-type=module", "-e", TRANSPILE, "--", file])
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Failure(spawn_failure(&e, "spawn", "node")))?;
    let stdin = child.stdin.take();
    let input = text.as_bytes().to_vec();
    let writer = std::thread::spawn(move || {
        if let Some(mut stdin) = stdin {
            let _ = stdin.write_all(&input);
        }
    });
    let output = child.wait_with_output()?;
    let _ = writer.join();
    if !output.status.success() {
        return Err(Failure(
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[derive(Clone, Debug)]
pub struct Change {
    pub status: String,
    pub path: String,
    pub old_path: String,
    pub code_changed: Option<bool>,
    /// A Rust source whose inline tests the commit changed: it is its own guard.
    pub inline_tests: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub path: String,
    pub old_path: String,
    pub added: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    NotJudged {
        why: String,
    },
    Finding(String),
    Run {
        tests: Vec<String>,
        sources: Vec<Source>,
        skipped: Vec<(String, &'static str)>,
    },
}

/// What a fix commit's diff asks of the runner, before anything runs.
#[must_use]
pub fn plan_fix_commit(subject: &str, message: &str, changes: &[Change]) -> Plan {
    if !is_fix_subject(subject) {
        return Plan::NotJudged {
            why: "not a fix commit".to_owned(),
        };
    }
    let mut sources = Vec::new();
    let mut skipped = Vec::new();
    let mut tests = Vec::new();
    for c in changes {
        let kind = classify_path(&c.path);
        let deleted = c.status.starts_with('D');
        if kind == Kind::Test {
            if !deleted && is_runnable_test(&c.path) {
                tests.push(c.path.clone());
            }
        } else if kind == Kind::Source
            || (c.old_path != c.path && classify_path(&c.old_path) == Kind::Source)
        {
            if !deleted && c.inline_tests && is_runnable_test(&c.path) {
                tests.push(c.path.clone());
            }
            if deleted {
                skipped.push((c.path.clone(), "deleted"));
            } else if c.code_changed == Some(false) {
                skipped.push((
                    c.path.clone(),
                    "emits the parent's code (types, comments or a rename only)",
                ));
            } else {
                sources.push(Source {
                    path: c.path.clone(),
                    old_path: c.old_path.clone(),
                    added: c.status.starts_with('A') || c.status.starts_with('C'),
                });
            }
        }
    }
    if sources.is_empty() {
        let mut kinds: Vec<&str> = changes
            .iter()
            .map(|c| classify_path(&c.path).name())
            .collect();
        kinds.sort_unstable();
        kinds.dedup();
        let mut kinds = kinds.join(", ");
        if kinds.is_empty() {
            "nothing".clone_into(&mut kinds);
        }
        let named = skipped
            .iter()
            .map(|(path, why)| format!("{path} {why}"))
            .collect::<Vec<_>>()
            .join("; ");
        let named = if named.is_empty() {
            named
        } else {
            format!("; {named}")
        };
        return Plan::NotJudged {
            why: format!("exempt: no source file changes its code ({kinds}{named})"),
        };
    }
    if let Some(line) = trailer(UNGUARDED_TRAILER, &trailer_block(message)) {
        return Plan::NotJudged {
            why: format!("exempt: {line}"),
        };
    }
    if tests.is_empty() {
        let paths: Vec<&str> = sources.iter().map(|s| s.path.as_str()).collect();
        let cargo = if paths.iter().any(|p| rust_reader::is_rust(p)) {
            " and no Rust test cargo runs"
        } else {
            ""
        };
        return Plan::Finding(format!(
            "changes {} and touches no test file vitest runs (src/ or tests/){cargo}",
            paths.join(", ")
        ));
    }
    tests.sort_by(|a, b| sb_js::cmp16(a, b));
    Plan::Run {
        tests,
        sources,
        skipped,
    }
}

/* ---- running ------------------------------------------------------------ */

/// The environment a child vitest gets: no `GIT_*` and no VITEST* markers of a parent run, except
/// the CPU budget.
#[must_use]
pub fn child_env(env: &Env) -> Env {
    env.iter()
        .filter(|(k, _)| {
            let k = k.to_string_lossy();
            !k.starts_with("GIT_") && (!k.starts_with("VITEST") || k == "VITEST_MAX_WORKERS")
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

fn git(cwd: &Path, env: &Env, args: &[&str]) -> Result<String> {
    crate::support::git(cwd, &child_env(env), args)
}

fn try_git(cwd: &Path, env: &Env, args: &[&str]) -> Option<String> {
    git(cwd, env, args).ok()
}

#[derive(Debug)]
pub struct RunResult {
    pub ok: bool,
    pub output: String,
}

/// Longest one vitest run may take.
pub const VITEST_TIMEOUT: Duration = Duration::from_secs(600);

/// What a stream has said so far; `closed` once it ended.
#[derive(Default)]
struct Heard {
    bytes: Vec<u8>,
    closed: bool,
}

fn listen(stream: Option<impl Read + Send + 'static>) -> Arc<Mutex<Heard>> {
    let heard = Arc::new(Mutex::new(Heard::default()));
    let into = Arc::clone(&heard);
    std::thread::spawn(move || {
        let mut chunk = [0; 8192];
        if let Some(mut stream) = stream {
            while let Ok(n @ 1..) = stream.read(&mut chunk) {
                let mut heard = into.lock().unwrap_or_else(PoisonError::into_inner);
                heard.bytes.extend(chunk.iter().take(n));
            }
        }
        into.lock().unwrap_or_else(PoisonError::into_inner).closed = true;
    });
    heard
}

#[cfg(unix)]
fn terminate(child: &mut std::process::Child) {
    if let Ok(pid) = i32::try_from(child.id()) {
        // SAFETY: kill(2) takes plain integers; the child is not waited for yet, so the pid is its own.
        #[allow(unsafe_code)]
        unsafe {
            libc::kill(pid, libc::SIGTERM)
        };
    }
}

#[cfg(not(unix))]
fn terminate(child: &mut std::process::Child) {
    let _ = child.kill();
}

/// One vitest run of `tests` in `dir`: ok when every test passed.
#[must_use]
pub fn run_vitest(
    env: &Env,
    dir: &Path,
    tests: &[String],
    node_modules: &Path,
    timeout: Duration,
) -> RunResult {
    let mut vitest = command("node", &child_env(env));
    vitest
        .arg(node_modules.join("vitest").join("vitest.mjs"))
        .arg("run")
        .args(tests)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    run_program(vitest, "node", timeout)
}

/// One run of a test program: ok when it ended with 0.
pub(crate) fn run_program(
    mut command: std::process::Command,
    program: &str,
    timeout: Duration,
) -> RunResult {
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            return RunResult {
                ok: false,
                output: spawn_failure(&e, "spawnSync", program),
            };
        }
    };
    let heard = [listen(child.stdout.take()), listen(child.stderr.take())];
    let started = Instant::now();
    // The run ends when the program did and both streams are closed. At the timeout the program is
    // told to end, and what its own children still hold open is not waited for.
    let mut timed_out = false;
    let mut ended = None;
    while ended.is_none() || !timed_out && !heard.iter().all(closed) {
        if ended.is_none() {
            match child.try_wait() {
                Ok(status) => ended = status,
                Err(_) => break,
            }
        }
        if !timed_out && started.elapsed() > timeout {
            timed_out = true;
            if ended.is_none() {
                terminate(&mut child);
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    RunResult {
        ok: ended.is_some_and(|s| s.success()),
        output: heard.iter().map(said).collect(),
    }
}

fn closed(stream: &Arc<Mutex<Heard>>) -> bool {
    stream.lock().unwrap_or_else(PoisonError::into_inner).closed
}

fn said(stream: &Arc<Mutex<Heard>>) -> String {
    let heard = stream.lock().unwrap_or_else(PoisonError::into_inner);
    String::from_utf8_lossy(&heard.bytes).into_owned()
}

#[derive(Debug)]
pub struct Commit {
    pub parent: Option<String>,
    pub subject: String,
    pub message: String,
    pub changes: Vec<Change>,
}

/// The commit's subject, message and changed files against its first parent.
pub fn read_commit(root: &Path, repo: &Path, env: &Env, sha: &str) -> Result<Commit> {
    let message = git(repo, env, &["log", "-1", "--format=%B", sha])?;
    let parent = try_git(
        repo,
        env,
        &["rev-parse", "--verify", "--quiet", &format!("{sha}^")],
    )
    .map(|p| sb_js::trim(&p).to_owned())
    .filter(|p| !p.is_empty());
    let mut changes = Vec::new();
    if let Some(parent) = &parent {
        let rows = git(repo, env, &["diff", "--name-status", "-M", parent, sha])?;
        for row in rows.split('\n').filter(|r| !r.is_empty()) {
            let mut fields = row.split('\t');
            let status = fields.next().unwrap_or_default();
            let first = fields.next().unwrap_or_default();
            let second = fields.next().unwrap_or_default();
            let renamed = status.starts_with('R') || status.starts_with('C');
            let mut change = Change {
                status: status.to_owned(),
                old_path: first.to_owned(),
                path: if renamed { second } else { first }.to_owned(),
                code_changed: None,
                inline_tests: false,
            };
            if classify_path(&change.path) == Kind::Source
                || classify_path(&change.old_path) == Kind::Source
            {
                let before = if status.starts_with('A') || status.starts_with('C') {
                    None
                } else {
                    try_git(
                        repo,
                        env,
                        &["show", &format!("{parent}:{}", change.old_path)],
                    )
                };
                let after = if status.starts_with('D') {
                    None
                } else {
                    try_git(repo, env, &["show", &format!("{sha}:{}", change.path)])
                };
                if rust_reader::is_rust(&change.path) {
                    let read = |text: &Option<String>| {
                        rust_reader::read(text.as_deref().unwrap_or_default(), false)
                    };
                    let (b, a) = (read(&before), read(&after));
                    change.code_changed = Some(b.product != a.product);
                    change.inline_tests = a.has_tests() && a.tests != b.tests;
                } else {
                    change.code_changed = Some(
                        emitted_code(root, env, before.as_deref(), &change.old_path)?
                            != emitted_code(root, env, after.as_deref(), &change.path)?,
                    );
                }
            }
            changes.push(change);
        }
    }
    let subject = message.split('\n').next().unwrap_or_default().to_owned();
    Ok(Commit {
        parent,
        subject,
        message,
        changes,
    })
}

/// Removes a file, not a directory, and not one that is absent.
fn remove_file(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(fs_failure(&e, "rm", path)),
        _ => Ok(()),
    }
}

/// Puts one source file back as the parent had it, in the worktree. A Rust file keeps the
/// inline tests of the commit.
fn revert_file(env: &Env, dir: &Path, parent: &str, source: &Source) -> Result<()> {
    let head = if rust_reader::is_rust(&source.path) {
        std::fs::read_to_string(dir.join(&source.path)).ok()
    } else {
        None
    };
    let keep = |before: String| match &head {
        Some(head) => rust_reader::keep_tests(&before, head),
        None => before,
    };
    // An added file is gone, unless it brought tests of its own.
    let before = if source.added {
        Some(keep(String::new())).filter(|kept| !kept.is_empty())
    } else {
        Some(keep(git(
            dir,
            env,
            &["show", &format!("{parent}:{}", source.old_path)],
        )?))
    };
    let mut written = None;
    if let Some(before) = before {
        let target = dir.join(&source.old_path);
        if let Some(up) = target.parent() {
            std::fs::create_dir_all(up)?;
        }
        std::fs::write(&target, before).map_err(|e| fs_failure(&e, "open", &target))?;
        written = Some(source.old_path.as_str());
    }
    if written != Some(source.path.as_str()) {
        remove_file(&dir.join(&source.path))?;
    }
    Ok(())
}

/// The test cases of a Rust file in the worktree.
fn cases(dir: &Path, file: &str) -> usize {
    if !rust_reader::is_rust(file) {
        return 0;
    }
    std::fs::read_to_string(dir.join(file)).map_or(0, |text| rust_reader::read(&text, false).cases)
}

fn restore_tree(env: &Env, dir: &Path) -> Result<()> {
    git(dir, env, &["checkout", "--force", "HEAD", "--", "."])?;
    git(dir, env, &["clean", "-fdq", "--exclude=node_modules"])?;
    Ok(())
}

#[cfg(unix)]
fn link_directory(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn link_directory(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_dir(target, link)
}

#[derive(Debug)]
pub struct Verdict {
    pub judged: bool,
    pub why: Option<String>,
    pub findings: Vec<String>,
    pub seconds: u64,
}

fn unjudged(why: String) -> Verdict {
    Verdict {
        judged: false,
        why: Some(why),
        findings: Vec::new(),
        seconds: 0,
    }
}

fn judged(findings: Vec<String>, seconds: u64) -> Verdict {
    Verdict {
        judged: true,
        why: None,
        findings,
        seconds,
    }
}

/// `Math.round(ms / 1000)`.
#[must_use]
pub fn rounded_seconds(started: Instant) -> u64 {
    u64::try_from((started.elapsed().as_millis() + 500) / 1000).unwrap_or(0)
}

pub struct Judge<'a> {
    /// The repository whose node_modules hold TypeScript.
    pub root: &'a Path,
    pub repo: &'a Path,
    pub env: &'a Env,
    pub node_modules: PathBuf,
}

impl Judge<'_> {
    /// The verdict for one commit.
    pub fn judge(
        &self,
        sha: &str,
        run: &mut dyn FnMut(&Path, &[String], &Path) -> RunResult,
        log: &mut dyn FnMut(&str),
    ) -> Result<Verdict> {
        let commit = read_commit(self.root, self.repo, self.env, sha)?;
        let Some(parent) = &commit.parent else {
            return Ok(unjudged("root commit".to_owned()));
        };
        let (tests, sources, skipped) =
            match plan_fix_commit(&commit.subject, &commit.message, &commit.changes) {
                Plan::NotJudged { why } => return Ok(unjudged(why)),
                Plan::Finding(finding) => return Ok(judged(vec![finding], 0)),
                Plan::Run {
                    tests,
                    sources,
                    skipped,
                } => (tests, sources, skipped),
            };
        for (file, why) in skipped {
            log(&format!("    {file}: {why}, not reverted"));
        }
        let started = Instant::now();
        let dir = self
            .repo
            .join(mkdtemp(self.repo, self.env, "fix-guarded-")?);
        let result = self.revert_runs(sha, parent, &dir, &tests, &sources, run, log);
        let dir_text = dir.to_string_lossy();
        let _ = try_git(
            self.repo,
            self.env,
            &["worktree", "remove", "--force", &dir_text],
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = try_git(self.repo, self.env, &["worktree", "prune"]);
        Ok(judged(result?, rounded_seconds(started)))
    }

    #[allow(clippy::too_many_arguments)]
    fn revert_runs(
        &self,
        sha: &str,
        parent: &str,
        dir: &Path,
        tests: &[String],
        sources: &[Source],
        run: &mut dyn FnMut(&Path, &[String], &Path) -> RunResult,
        log: &mut dyn FnMut(&str),
    ) -> Result<Vec<String>> {
        let env = self.env;
        let dir_text = dir.to_string_lossy();
        git(
            self.repo,
            env,
            &["worktree", "add", "--detach", "--quiet", &dir_text, sha],
        )?;
        let link = dir.join("node_modules");
        link_directory(&self.node_modules, &link).map_err(|e| {
            let call = format!("symlink '{}' ->", self.node_modules.display());
            fs_failure(&e, &call, &link)
        })?;
        let mut findings = Vec::new();
        let baseline = run(dir, tests, &self.node_modules);
        if !baseline.ok {
            findings.push(format!(
                "its tests ({}) fail with the fix in place, so no revert can be judged",
                tests.join(", ")
            ));
            log(&sb_js::slice16(&baseline.output, -2000, None));
            return Ok(findings);
        }
        for source in sources {
            let held = cases(dir, &source.path);
            revert_file(env, dir, parent, source)?;
            let reverted = run(dir, tests, &self.node_modules);
            // The revert of a `mod` line takes the tests of that module out of the build. Tests
            // the revert took out of the file itself do not count.
            let gone = passed(&reverted.output) < passed(&baseline.output)
                && cases(dir, &source.old_path) >= held;
            let green = reverted.ok && !gone;
            let what = if green {
                "tests stay green"
            } else if reverted.ok {
                "tests are no longer built"
            } else {
                "tests turn red"
            };
            log(&format!("    {} reverted: {what}", source.path));
            if green {
                findings.push(format!(
                    "{}: reverting it leaves {} green — no test the commit touched depends on it",
                    source.path,
                    tests.join(", ")
                ));
            }
            restore_tree(env, dir)?;
        }
        Ok(findings)
    }
}

/* ---- command line ------------------------------------------------------- */

/// What clears a finding; `unguarded` holds the shas oldest first.
#[must_use]
pub fn remedy(unguarded: &[String]) -> String {
    let short = |sha: &String| sb_js::slice16(sha, 0, Some(12)).into_owned();
    let mut lines: Vec<String> = [
        "A fix commit above has no test that fails without it. Each fix commit is judged alone, by its own",
        "diff and its own message: a test or a Fix-Unguarded: line in a later commit clears nothing. These",
        "commits are not on main yet, so put the test into the fix commit itself before you push. Stage the",
        "test, then (newest commit first, in the order below: a rewrite changes every later commit's sha):",
    ]
    .map(str::to_owned)
    .to_vec();
    for sha in unguarded.iter().rev() {
        let at = short(sha);
        lines.push(format!(
            "  git commit --fixup={at} && git rebase --autosquash --rebase-merges {at}~1"
        ));
    }
    lines.extend(
        [
            "When the fix truly cannot be tested, that commit's own message says why in a trailer (its last paragraph)",
            "  Fix-Unguarded: <why no test can tell the fixed code from the old>",
            "which you add with an amend! commit, whose body becomes the fix commit's whole message:",
        ]
        .map(str::to_owned),
    );
    for sha in unguarded.iter().rev() {
        let at = short(sha);
        lines.push(format!(
            "  {{ git log -1 --format='amend! %s%n%n%B' {at}; echo 'Fix-Unguarded: <why>'; }} > \"$TMPDIR/msg\" &&"
        ));
        lines.push(format!(
            "    git commit --allow-empty -F \"$TMPDIR/msg\" && git rebase --autosquash --rebase-merges {at}~1"
        ));
    }
    lines.extend(
        [
            "--rebase-merges keeps a merge of main a merge; without it main's commits are copied onto the branch.",
            "A merge whose conflicts you resolved stops the rebase there: resolve it again, then git rebase --continue.",
            "Never force-push a branch you already pushed: push the rewritten commits to a new branch.",
            "docs/contracts/fix-needs-a-red-test.md",
        ]
        .map(str::to_owned),
    );
    lines.join("\n")
}

/// The command: the repository is the current directory's, the tools are this repository's.
pub fn main(ctx: &mut Ctx<'_>, args: &[String]) -> Result<i32> {
    let repo = ctx.cwd.clone();
    let env = ctx.env.clone();
    let root = ctx.root.clone();
    let list = arg_value(args, "--commits")
        .flatten()
        .filter(|s| !s.is_empty());
    let shas: Vec<String> = if let Some(list) = list {
        list.split(',')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    } else {
        let head = arg_value(args, "--head").flatten().unwrap_or("HEAD");
        let mut base = arg_value(args, "--base")
            .flatten()
            .unwrap_or("origin/main")
            .to_owned();
        let commit = format!("{base}^{{commit}}");
        if try_git(&repo, &env, &["cat-file", "-e", &commit]).is_none() {
            let fallback = try_git(&repo, &env, &["merge-base", head, "origin/main"])
                .map(|s| sb_js::trim(&s).to_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("{head}^"));
            ctx.log(&format!(
                "check-fix-guarded: base {base} is not a commit here; using {fallback}"
            ));
            base = fallback;
        }
        let range = format!("{base}..{head}");
        git(
            &repo,
            &env,
            &[
                "rev-list",
                "--reverse",
                "--topo-order",
                "--no-merges",
                &range,
            ],
        )?
        .split('\n')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
    };
    let judge = Judge {
        root: &root,
        repo: &repo,
        env: &env,
        node_modules: root.join("node_modules"),
    };
    let mut fixes = 0;
    let mut seconds = 0;
    let mut unguarded = Vec::new();
    for sha in &shas {
        let subject = git(&repo, &env, &["log", "-1", "--format=%s", sha])?;
        let subject = sb_js::trim(&subject).to_owned();
        if !is_fix_subject(&subject) {
            continue;
        }
        fixes += 1;
        ctx.log(&format!("  {} {subject}", sb_js::slice16(sha, 0, Some(8))));
        let verdict = judge.judge(
            sha,
            &mut |dir, tests, node_modules| run_tests(&env, &repo, dir, tests, node_modules),
            &mut |line| ctx.log(line),
        )?;
        seconds += verdict.seconds;
        if !verdict.judged {
            ctx.log(&format!(
                "    not judged: {}",
                verdict.why.unwrap_or_default()
            ));
        } else if verdict.findings.is_empty() {
            ctx.log(&format!("    guarded ({}s)", verdict.seconds));
        } else {
            unguarded.push(sha.clone());
            for f in &verdict.findings {
                ctx.error(&format!("    - {f}"));
            }
        }
    }
    ctx.log(&format!(
        "check-fix-guarded: {} commit(s), {fixes} fix commit(s), {} unguarded, {seconds}s of test runs",
        shas.len(),
        unguarded.len()
    ));
    if unguarded.is_empty() {
        Ok(0)
    } else {
        ctx.error(&remedy(&unguarded));
        Ok(1)
    }
}
