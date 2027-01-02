//! `common/strada-home-entry.ts`: `<app home>/<segments>`, where the runtime keeps per-user
//! state. Where the app home is somewhere else than `~/.strada`, an entry that exists only at
//! the old place is still used there, and a notice names both paths once.

use std::cell::RefCell;
use std::collections::HashSet;
use std::io;

use sb_js::path;
use sb_log::runtime_paths::{self, Env, Platform};
use sb_log::{Meta, get_logger};

/// [`resolve_strada_home_entry_in`] for this process.
pub fn resolve_strada_home_entry(segments: &[&str]) -> String {
    let env = runtime_paths::process_env();
    resolve_strada_home_entry_in(&env, &runtime_paths::home_dir(), segments)
}

/// `resolveStradaHomeEntry` with the environment and the home folder given.
pub fn resolve_strada_home_entry_in(env: &Env, home: &str, segments: &[&str]) -> String {
    let cwd = runtime_paths::resolve_launch_cwd(env, home);
    let app_home = runtime_paths::resolve_strada_home(env, home, &cwd, Platform::current());
    let under = |first: &[&str]| {
        let mut parts = first.to_vec();
        parts.extend_from_slice(segments);
        path::join(&parts)
    };
    let target = under(&[&app_home]);
    let legacy = under(&[home, ".strada"]);
    if legacy == target || present(&target) || !present(&legacy) {
        return target;
    }
    notice_legacy(&legacy, &target);
    legacy
}

/// Whether something is at `path`. Only "not there" counts as absent: an entry that cannot be
/// inspected is reported present, so that the caller's own read of it fails closed.
fn present(path: &str) -> bool {
    match std::fs::metadata(sb_log::node_fs::named(path)) {
        Ok(_) => true,
        Err(error) => !matches!(
            error.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
        ),
    }
}

thread_local! {
    static NOTICED: RefCell<HashSet<String>> = RefCell::default();
}

fn notice_legacy(legacy: &str, target: &str) {
    if !NOTICED.with_borrow_mut(|noticed| noticed.insert(legacy.to_owned())) {
        return;
    }
    let message = format!(
        "Using {legacy}, left from before Strada kept this under its app home; move it to \
         {target} to keep it with the rest of this installation's state."
    );
    let mut meta = Meta::new();
    meta.insert("legacy", legacy);
    meta.insert("target", target);
    // A CLI command runs without the runtime's logger; the operator still has to see this.
    let logged = get_logger()
        .ok()
        .is_some_and(|logger| logger.warn(message.as_str(), Some(meta)).is_ok());
    if !logged {
        sb_log::patient::console_error(&message);
    }
}
