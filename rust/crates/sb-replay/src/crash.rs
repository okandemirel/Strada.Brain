//! The crash points of the process under test. A point is a name; when the run was given a
//! point to stop at (`SB_CRASH_AT`, a prefix of the name; `SB_CRASH_NTH`), reaching it writes
//! the name to `SB_CRASH_ANNOUNCE` and waits there to be killed. Without those the call costs a
//! flag read. `node/crash.mjs` is the same for the original.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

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
            nth: std::env::var("SB_CRASH_NTH")
                .ok()
                .and_then(|n| n.parse().ok())
                .unwrap_or(1),
            announce: std::env::var_os("SB_CRASH_ANNOUNCE")?.into(),
            seen: AtomicU64::new(0),
        })
    })
    .as_ref()
}

/// A named point. Returns unless this is where the run is to stop.
pub fn point(name: &str) {
    let Some(plan) = plan() else { return };
    if !name.starts_with(&plan.at) || plan.seen.fetch_add(1, Ordering::SeqCst) + 1 != plan.nth {
        return;
    }
    let part = plan.announce.with_extension("part");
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
/// collapsed to single spaces.
pub fn sql_point(phase: &str, sql: &str) {
    if plan().is_some() {
        let words: Vec<&str> = sql.split_whitespace().collect();
        point(&format!("{phase} sql {}", words.join(" ")));
    }
}
