//! `agent-core/observers/git-state-observer.ts`: uncommitted changes. `collect()` answers what the
//! last refresh found and starts the next one.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::jsre::{RegExp, replace_all, split};
use sb_js::number::number_to_string;
use sb_proc::utils::execFileNoThrow::exec_file_no_throw;
use sb_rt::{date_now, start, yield_now};

use crate::agent_core::observation_types::{
    AgentObservation, ObservationOptions, ObservationSource, Observer, create_observation,
};

/// Paths the system itself writes into the project.
pub const SYSTEM_OUTPUT_PREFIXES: [&str; 2] = [".strada/", "Recordings/"];
/// Reported again when the user's uncommitted count grew by this many files or this share.
pub const GIT_REPORT_GROWTH_MIN: f64 = 25.0;
pub const GIT_REPORT_GROWTH_SHARE: f64 = 0.1;
/// The stable head of the summary.
pub const GIT_SUMMARY_PREFIX: &str =
    "Uncommitted changes in the project's working tree (outside Strada's own output): ";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ByStatus {
    pub modified: f64,
    pub untracked: f64,
    pub deleted: f64,
    pub added: f64,
    pub renamed: f64,
}

impl ByStatus {
    fn entries(&self) -> [(&'static str, f64); 5] {
        [
            ("modified", self.modified),
            ("untracked", self.untracked),
            ("deleted", self.deleted),
            ("added", self.added),
            ("renamed", self.renamed),
        ]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GitStatusBreakdown {
    pub total: f64,
    /// Changes outside [`SYSTEM_OUTPUT_PREFIXES`].
    pub own: f64,
    pub system_output: f64,
    pub by_status: ByStatus,
    /// Top-level directories of the user's changes, most first.
    pub top_dirs: Vec<(JsString, f64)>,
    pub sample: Vec<JsString>,
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn pattern(source: &str, flags: &str) -> Result<RegExp, AppError> {
    RegExp::new(&units(source), flags).map_err(|e| AppError::new(e.message))
}

fn trimmed(text: &[u16]) -> &[u16] {
    sb_js::trim_units(text)
}

fn index_of(hay: &[u16], needle: &str) -> Option<usize> {
    let needle = units(needle);
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Git quotes a path holding unusual bytes.
fn unquoted(path: &[u16]) -> Result<Vec<u16>, AppError> {
    let quote = u16::from(b'"');
    if path.len() < 2 || path.first() != Some(&quote) || path.last() != Some(&quote) {
        return Ok(path.to_vec());
    }
    let inner = path.get(1..path.len() - 1).unwrap_or_default();
    let replaced = |text: &[u16], source: &str, with: &str| {
        replace_all(text, &mut pattern(source, "g")?, &units(with))
            .map_err(|e| AppError::new(e.message))
    };
    let unescaped = replaced(inner, r#"\\(["\\])"#, "$1")?;
    replaced(&unescaped, r"\\[trn]", "")
}

/// Classifies `git status --porcelain` lines.
pub fn summarize_git_status(lines: &[JsString]) -> Result<GitStatusBreakdown, AppError> {
    let mut by_status = ByStatus::default();
    let mut dirs: Vec<(JsString, f64)> = Vec::new();
    let mut sample = Vec::new();
    let mut own = 0.0;
    let mut system_output = 0.0;
    for raw in lines {
        if trimmed(raw.units()).is_empty() {
            continue;
        }
        let code = raw.slice(0, Some(2));
        let rest = raw.slice(3, None);
        let mut path = trimmed(rest.units());
        if let Some(arrow) = index_of(path, " -> ") {
            path = path.get(arrow + 4..).unwrap_or_default();
        }
        let path = unquoted(path)?;
        if SYSTEM_OUTPUT_PREFIXES
            .iter()
            .any(|prefix| path.starts_with(&units(prefix)))
        {
            system_output += 1.0;
            continue;
        }
        own += 1.0;
        let has = |letter: u8| code.units().contains(&u16::from(letter));
        let counted = if has(b'?') {
            &mut by_status.untracked
        } else if has(b'R') {
            &mut by_status.renamed
        } else if has(b'D') {
            &mut by_status.deleted
        } else if has(b'A') {
            &mut by_status.added
        } else {
            &mut by_status.modified
        };
        *counted += 1.0;
        let top = match path.iter().position(|&u| u == u16::from(b'/')) {
            Some(slash) => JsString::from_units(path.get(..slash).unwrap_or_default().to_vec()),
            None => ".".into(),
        };
        match dirs.iter_mut().find(|(dir, _)| *dir == top) {
            Some((_, n)) => *n += 1.0,
            None => dirs.push((top, 1.0)),
        }
        if sample.len() < 10 {
            sample.push(JsString::from_units(trimmed(raw.units()).to_vec()));
        }
    }
    sb_js::sort_by(&mut dirs, |a, b| b.1 - a.1);
    dirs.truncate(5);
    Ok(GitStatusBreakdown {
        total: own + system_output,
        own,
        system_output,
        by_status,
        top_dirs: dirs,
        sample,
    })
}

/// `describeGitStatus`.
pub fn describe_git_status(breakdown: &GitStatusBreakdown, since_last_report: f64) -> JsString {
    let parts: Vec<String> = breakdown
        .by_status
        .entries()
        .into_iter()
        .filter(|(_, n)| *n != 0.0)
        .map(|(name, n)| format!("{} {name}", number_to_string(n)))
        .collect();
    let mut out = JsString::from(format!(
        "{GIT_SUMMARY_PREFIX}{} — {}",
        number_to_string(breakdown.own),
        parts.join(", ")
    ));
    let dirs: Vec<JsString> = breakdown
        .top_dirs
        .iter()
        .map(|(dir, n)| {
            let mut entry = dir.clone();
            entry.push_str(&format!(" ({})", number_to_string(*n)));
            entry
        })
        .collect();
    let dirs = sb_js::js_join(&dirs, ", ");
    if !dirs.is_empty() {
        out.push_str("; top: ");
        out.push(&dirs);
    }
    if since_last_report > 0.0 {
        out.push_str(&format!(
            "; +{} since the last report",
            number_to_string(since_last_report)
        ));
    }
    if breakdown.system_output > 0.0 {
        out.push_str(&format!(
            "; {} more under Strada's own output ({})",
            number_to_string(breakdown.system_output),
            SYSTEM_OUTPUT_PREFIXES.join(", ")
        ));
    }
    out
}

/// The first non-zero count, then only meaningful growth.
pub fn should_report_git_growth(own: f64, last_reported: f64) -> bool {
    if own <= 0.0 {
        return false;
    }
    if last_reported <= 0.0 {
        return true;
    }
    own - last_reported
        >= GIT_REPORT_GROWTH_MIN.max((last_reported * GIT_REPORT_GROWTH_SHARE).ceil())
}

/// What a git run answers.
pub struct GitRun {
    pub exit_code: i64,
    pub stdout: JsString,
}

/// `GitRunner`: arguments and the timeout in milliseconds. The call starts the run.
pub type GitRunner = Rc<dyn Fn(Vec<String>, f64) -> LocalFuture<'static, Result<GitRun, AppError>>>;

fn system_git() -> GitRunner {
    Rc::new(|args, timeout_ms| {
        let run = exec_file_no_throw("git", &args, Some(timeout_ms), None, None);
        Box::pin(async move {
            let done = run.await.map_err(|e| AppError::new(e.to_string()))?;
            Ok(GitRun {
                exit_code: done.exit_code,
                stdout: done.stdout,
            })
        })
    })
}

struct Inner {
    project_path: String,
    check_interval_ms: f64,
    run_git: GitRunner,
    last_reported_own: Cell<f64>,
    last_check_ms: Cell<f64>,
    pending_result: RefCell<Vec<AgentObservation>>,
    refresh_in_flight: Cell<bool>,
}

pub struct GitStateObserver(Rc<Inner>);

impl GitStateObserver {
    pub fn new(
        project_path: impl Into<String>,
        check_interval_ms: Option<f64>,
        run_git: Option<GitRunner>,
    ) -> Self {
        Self(Rc::new(Inner {
            project_path: project_path.into(),
            check_interval_ms: check_interval_ms.unwrap_or(120_000.0),
            run_git: run_git.unwrap_or_else(system_git),
            last_reported_own: Cell::new(0.0),
            last_check_ms: Cell::new(0.0),
            pending_result: RefCell::default(),
            refresh_in_flight: Cell::new(false),
        }))
    }

    /// The refresh the next `collect()` would report.
    #[cfg(any(test, feature = "test-hooks"))]
    pub async fn refresh_now(&self) -> Result<(), AppError> {
        start(refresh(self.0.clone())).await
    }
}

async fn refresh(this: Rc<Inner>) -> Result<(), AppError> {
    let args = ["-C", &this.project_path, "status", "--porcelain"]
        .map(str::to_owned)
        .to_vec();
    let result = (this.run_git)(args, 5000.0).await?;
    if result.exit_code != 0 {
        return Ok(());
    }
    // Not trimmed at the front: porcelain's first column may be a space.
    let status = sb_js::jsre::replace(result.stdout.units(), &mut pattern(r"\r?\n+$", "")?, &[]);
    let lines: Vec<JsString> = if status.is_empty() {
        Vec::new()
    } else {
        split(&status, &pattern(r"\r?\n", "")?, None)
            .into_iter()
            .map(|line| JsString::from_units(line.unwrap_or_default()))
            .collect()
    };
    let breakdown = summarize_git_status(&lines)?;
    if breakdown.own == 0.0 {
        // A clean tree resets the baseline.
        this.last_reported_own.set(0.0);
        return Ok(());
    }
    let last = this.last_reported_own.get();
    if !should_report_git_growth(breakdown.own, last) {
        return Ok(());
    }
    let since_last_report = if last > 0.0 {
        breakdown.own - last
    } else {
        0.0
    };
    this.last_reported_own.set(breakdown.own);
    let observation = observe(&this.project_path, &breakdown, since_last_report);
    *this.pending_result.borrow_mut() = vec![observation];
    Ok(())
}

fn observe(
    project_path: &str,
    breakdown: &GitStatusBreakdown,
    since_last_report: f64,
) -> AgentObservation {
    let mut by_status = Object::new();
    for (name, n) in breakdown.by_status.entries() {
        by_status.insert(name, Value::from(n));
    }
    let top_dirs = breakdown
        .top_dirs
        .iter()
        .map(|(dir, n)| Value::Array(vec![Value::String(dir.clone()), Value::from(*n)]))
        .collect();
    let files = breakdown
        .sample
        .iter()
        .map(|line| Value::String(line.clone()))
        .collect();
    let mut context = Object::new();
    context.insert("uncommittedCount", Value::from(breakdown.own));
    context.insert("systemOutputCount", Value::from(breakdown.system_output));
    context.insert("byStatus", Value::Object(by_status));
    context.insert("topDirs", Value::Array(top_dirs));
    context.insert("files", Value::Array(files));
    context.insert("sinceLastReport", Value::from(since_last_report));
    // The measurement's root: an investigation of it must run there.
    context.insert("measuredIn", Value::from(project_path));
    create_observation(
        ObservationSource::Git,
        describe_git_status(breakdown, since_last_report),
        ObservationOptions {
            priority: Some(30.0),
            context: Some(context),
            actionable: None,
        },
    )
}

impl Inner {
    fn refresh_in_background(self: &Rc<Self>) {
        if self.refresh_in_flight.replace(true) {
            return;
        }
        let this = self.clone();
        let refreshing = start(refresh(this.clone()));
        start(async move {
            // A failing git command is not fatal. The `.finally()` runs one microtask after the
            // `.catch()`.
            let _ = refreshing.await;
            yield_now().await;
            this.refresh_in_flight.set(false);
        });
    }
}

impl Observer for GitStateObserver {
    fn name(&self) -> &str {
        "git-state-observer"
    }

    fn collect(&self) -> Result<Vec<AgentObservation>, AppError> {
        let now = date_now();
        if now - self.0.last_check_ms.get() < self.0.check_interval_ms {
            return Ok(Vec::new());
        }
        self.0.last_check_ms.set(now);

        // The cached result, and the next refresh.
        let cached = self.0.pending_result.take();
        self.0.refresh_in_background();
        Ok(cached)
    }
}
