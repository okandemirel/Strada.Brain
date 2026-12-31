//! `common/path-containment.ts`: is this path inside that root? Both functions compare the
//! strings they are given; no link is followed. Contract: `docs/contracts/path-containment.md`.

use sb_js::path;
use sb_log::runtime_paths::safe_current_working_directory;

/// The two path operations the answer depends on.
pub trait PathRules {
    fn is_absolute(&self, p: &str) -> bool;
    fn relative(&self, from: &str, to: &str) -> String;
}

fn cwd() -> String {
    safe_current_working_directory("/")
}

/// `path.posix`.
pub struct Posix;

/// `path.win32`.
pub struct Win32;

impl PathRules for Posix {
    fn is_absolute(&self, p: &str) -> bool {
        path::posix::is_absolute(p)
    }

    fn relative(&self, from: &str, to: &str) -> String {
        path::posix::relative(from, to, cwd)
    }
}

impl PathRules for Win32 {
    fn is_absolute(&self, p: &str) -> bool {
        path::win32::is_absolute(p)
    }

    fn relative(&self, from: &str, to: &str) -> String {
        path::win32::relative(from, to, cwd)
    }
}

/// `node:path`, the rules of the machine.
#[cfg(not(windows))]
pub const NATIVE: Posix = Posix;
#[cfg(windows)]
pub const NATIVE: Win32 = Win32;

/// The step from `root` to `candidate`, or nothing when it climbs out or changes drive.
fn step_within(root: &str, candidate: &str, rules: &dyn PathRules) -> Option<String> {
    let step = rules.relative(root, candidate);
    // Either separator: Windows accepts both.
    let first = step.split(['\\', '/']).next().unwrap_or_default();
    if rules.is_absolute(&step) || first == ".." {
        return None;
    }
    Some(step)
}

/// `candidate` is `root` itself or anywhere below it.
pub fn is_at_or_inside(root: &str, candidate: &str, rules: &dyn PathRules) -> bool {
    step_within(root, candidate, rules).is_some()
}

/// `candidate` is below `root`: `root` itself does not count.
pub fn is_strictly_inside(root: &str, candidate: &str, rules: &dyn PathRules) -> bool {
    step_within(root, candidate, rules).is_some_and(|step| !step.is_empty())
}
