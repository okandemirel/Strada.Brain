//! The file writes of the port as crash points: this binary puts its own `open`, `rename`, `link`
//! and `unlink` in front of the C library's, so that every writer is met and no product code names
//! a point. The points read as those of `sb-replay/node/crash.mjs`.

#![allow(unsafe_code)]

use std::cell::Cell;
use std::ffi::{CStr, c_char, c_int};
use std::sync::atomic::{AtomicBool, Ordering};

static ARMED: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// A point writes files of its own.
    static INSIDE: Cell<bool> = const { Cell::new(false) };
}

/// From here on the writes are points.
pub fn arm() {
    ARMED.store(true, Ordering::SeqCst);
}

/// `named` of `node/crash.mjs`: the name of the file without what is drawn for each run.
fn named(path: &str) -> String {
    let mut name = path.rsplit('/').next().unwrap_or(path).to_owned();
    for (pattern, with) in [
        (r"[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}", "<uuid>"),
        (r"^[0-9a-f]{16}\.", "<hash>."),
        (r"^[0-9a-f]{8}$", "<hash>"),
        // A delegate's note: what was asked, and a hash that holds the time.
        (r"-[0-9a-f]{8}(?=\.md$)", "-<hash>"),
        (r"(?<=^strada-.*-)[A-Za-z0-9]{6}$", "<drawn>"),
        (r"^task-[0-9a-f]{8}-", "task-<id>-"),
        (r"(\.\d+)+(\.[0-9a-f]{8})?\.tmp$", ".<drawn>.tmp"),
        (r"\.abandoned\.\d+\.[0-9a-f]+$", ".abandoned.<drawn>"),
    ] {
        let mut regex = sb_js::Regex::new(pattern, "g").unwrap();
        name = regex.replace_with(&name, |_| with.to_owned()).unwrap();
    }
    name
}

/// # Safety
///
/// `path` is a C string, as the function this stands in for asks.
unsafe fn around<T>(verb: &str, path: *const c_char, call: impl FnOnce() -> T) -> T {
    if !ARMED.load(Ordering::SeqCst) || path.is_null() || INSIDE.get() {
        return call();
    }
    // SAFETY: the caller's.
    let path = unsafe { CStr::from_ptr(path) }.to_string_lossy();
    // What SQLite keeps beside a database is its own; the statements are the points there.
    if ["-wal", "-shm", "-journal"]
        .iter()
        .any(|end| path.ends_with(end))
    {
        return call();
    }
    INSIDE.set(true);
    let what = format!("fs {verb} {}", named(&path));
    sb_replay::crash::point(&format!("before {what}"));
    INSIDE.set(false);
    let out = call();
    INSIDE.set(true);
    sb_replay::crash::point(&format!("after {what}"));
    INSIDE.set(false);
    out
}

/// The C library's own function of this name.
macro_rules! real {
    ($name:literal as $kind:ty) => {{
        // SAFETY: the name is a C string, and the symbol has this type.
        unsafe {
            let found = libc::dlsym(libc::RTLD_NEXT, $name.as_ptr());
            assert!(!found.is_null());
            std::mem::transmute::<*mut libc::c_void, $kind>(found)
        }
    }};
}

/// Variadic in C; the mode is read whether or not it was passed, which these platforms allow.
#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
unsafe extern "C" fn open64(path: *const c_char, flags: c_int, mode: libc::mode_t) -> c_int {
    let open = real!(c"open64" as unsafe extern "C" fn(*const c_char, c_int, ...) -> c_int);
    // SAFETY: the caller's arguments, passed on.
    let call = || unsafe { open(path, flags, mode) };
    if flags & (libc::O_TRUNC | libc::O_EXCL) == 0 {
        return call();
    }
    // SAFETY: the caller's path.
    unsafe { around("write", path, call) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rename(from: *const c_char, to: *const c_char) -> c_int {
    let rename = real!(c"rename" as unsafe extern "C" fn(*const c_char, *const c_char) -> c_int);
    // SAFETY: the caller's arguments, passed on.
    unsafe { around("rename", to, || rename(from, to)) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn linkat(
    from_at: c_int,
    from: *const c_char,
    to_at: c_int,
    to: *const c_char,
    flags: c_int,
) -> c_int {
    let link = real!(
        c"linkat"
            as unsafe extern "C" fn(c_int, *const c_char, c_int, *const c_char, c_int) -> c_int
    );
    // SAFETY: the caller's arguments, passed on.
    unsafe { around("link", to, || link(from_at, from, to_at, to, flags)) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn unlink(path: *const c_char) -> c_int {
    let unlink = real!(c"unlink" as unsafe extern "C" fn(*const c_char) -> c_int);
    // SAFETY: the caller's argument, passed on.
    unsafe { around("unlink", path, || unlink(path)) }
}
