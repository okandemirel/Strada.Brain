//! The crash points of the process under test. A point is a name; when the run was given a
//! point to stop at (`SB_CRASH_AT`, a prefix of the name; `SB_CRASH_NTH`, which time it is
//! reached, digits, from 1), reaching it writes the name to `SB_CRASH_ANNOUNCE` and waits
//! there to be killed. Without those the call costs a flag read. `node/crash.mjs` is the same
//! for the original.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

struct Plan {
    at: String,
    nth: u64,
    announce: PathBuf,
    seen: AtomicU64,
}

fn plan() -> Option<&'static Plan> {
    static PLAN: OnceLock<Option<Plan>> = OnceLock::new();
    PLAN.get_or_init(|| {
        Some(Plan {
            at: std::env::var("SB_CRASH_AT").ok()?,
            nth: std::env::var_os("SB_CRASH_NTH").map_or(1, |n| count(&n.to_string_lossy())),
            announce: std::env::var_os("SB_CRASH_ANNOUNCE")?.into(),
            seen: AtomicU64::new(0),
        })
    })
    .as_ref()
}

/// A count that is not one ends the process: a run stopped somewhere else would still look like
/// a result.
fn count(text: &str) -> u64 {
    let digits = text.bytes().all(|b| b.is_ascii_digit());
    match text.parse() {
        Ok(n) if digits && n > 0 => n,
        _ => {
            let _ = writeln!(
                std::io::stderr(),
                "sb-replay: SB_CRASH_NTH is not a count: {text:?}"
            );
            std::process::abort();
        }
    }
}

/// `SB_CRASH_TRACE`: the file each point reached is appended to, a line each, so that a test can
/// choose the points it stops at.
fn trace() -> Option<&'static Mutex<File>> {
    static TRACE: OnceLock<Option<Mutex<File>>> = OnceLock::new();
    TRACE
        .get_or_init(|| {
            let path = std::env::var_os("SB_CRASH_TRACE")?;
            let file = OpenOptions::new().append(true).create(true).open(path);
            file.ok().map(Mutex::new)
        })
        .as_ref()
}

/// A named point. Returns unless this is where the run is to stop.
pub fn point(name: &str) {
    if let Some(trace) = trace() {
        let mut file = trace.lock().unwrap_or_else(PoisonError::into_inner);
        let line = format!("{}\n", name.replace('\n', " "));
        // A trace that cannot be written chooses no points, which the test sees.
        let _ = file.write_all(line.as_bytes());
    }
    let Some(plan) = plan() else { return };
    if !name.starts_with(&plan.at) || plan.seen.fetch_add(1, Ordering::SeqCst) + 1 != plan.nth {
        return;
    }
    let mut part = plan.announce.clone().into_os_string();
    part.push(".part");
    if std::fs::write(&part, name)
        .and_then(|()| std::fs::rename(&part, &plan.announce))
        .is_err()
    {
        // Nobody would know to kill it: end at once, which the driver reports.
        std::process::abort();
    }
    loop {
        std::thread::park();
    }
}

/// The point before or after an SQL statement: `before sql <text>`, the white space of the text
/// (JavaScript's) collapsed to single spaces.
pub fn sql_point(phase: &str, sql: &str) {
    if plan().is_some() || trace().is_some() {
        let words: Vec<&str> = sql
            .split(sb_js::is_js_space)
            .filter(|w| !w.is_empty())
            .collect();
        point(&format!("{phase} sql {}", words.join(" ")));
    }
}
