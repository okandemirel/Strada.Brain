//! A workspace lease and the real checkout it was seeded from.

use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::MetadataExt;

use sb_js::json::{self, Value};
use sb_js::path;
use sb_rt::date_now;

use super::Lru;
use crate::security::user_authorized_paths::current_dir;

const LEASE_OWNER_FILE: &str = ".strada-lease-owner.json";
/// An owner file that changed less than this long before a read is read again next time: a
/// filesystem stamps in ticks.
const LEASE_OWNER_SETTLED_NS: i128 = 5_000_000_000;

#[derive(Clone)]
struct Cached {
    stamp: String,
    owner: Option<String>,
}

thread_local! {
    static OWNERS: RefCell<Lru<Cached>> = RefCell::new(Lru::new());
}

/// Test observers: the times the owner file's stat reports, and how often it is read.
#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub mod observers {
    use std::cell::Cell;

    thread_local! {
        static TIMES: Cell<Option<(i128, i128)>> = const { Cell::new(None) };
        static READS: Cell<usize> = const { Cell::new(0) };
    }

    /// `(mtime, ctime)` in nanoseconds, reported on this thread while set.
    pub fn pin_owner_times(times: Option<(i128, i128)>) {
        TIMES.set(times);
    }

    pub fn owner_reads() -> usize {
        READS.get()
    }

    pub(super) fn times(real: (i128, i128)) -> (i128, i128) {
        TIMES.get().unwrap_or(real)
    }

    pub(super) fn count_read() {
        READS.set(READS.get() + 1);
    }
}

#[cfg(any(test, feature = "test-hooks"))]
pub(super) fn cached_owners() -> usize {
    OWNERS.with_borrow(|cache| cache.0.len())
}

/// `parsed.projectRoot` of the owner file, resolved, when it is a string with something in it.
fn read_owner(file: &str) -> Option<String> {
    #[cfg(any(test, feature = "test-hooks"))]
    observers::count_read();
    let bytes = fs::read(file).ok()?;
    let parsed = json::parse(&String::from_utf8_lossy(&bytes)).ok()?;
    let Value::Object(object) = &parsed else {
        return None;
    };
    let Some(Value::String(root)) = object.get("projectRoot") else {
        return None;
    };
    (!root.is_empty()).then(|| path::resolve(&[&root.to_string_lossy()], current_dir))
}

/// The real checkout a lease was seeded from, read from the lease's owner file, or nothing when
/// the root is not a lease. Cached while the file's size, times and inode stay what they were.
pub fn lease_owner_root_of(project_root: &str) -> Option<String> {
    let file = path::join(&[project_root, LEASE_OWNER_FILE]);
    // Taken before the stat, so a write that lands during this call counts as fresh.
    let started_ns = date_now() as i128 * 1_000_000;
    let stat = fs::metadata(&file).ok()?;
    let ns = |seconds: i64, nanos: i64| i128::from(seconds) * 1_000_000_000 + i128::from(nanos);
    let mtime = ns(stat.mtime(), stat.mtime_nsec());
    let ctime = ns(stat.ctime(), stat.ctime_nsec());
    #[cfg(any(test, feature = "test-hooks"))]
    let (mtime, ctime) = observers::times((mtime, ctime));
    let stamp = format!("{}:{mtime}:{ctime}:{}", stat.size(), stat.ino());
    if let Some(cached) = OWNERS.with_borrow_mut(|cache| cache.get(project_root))
        && cached.stamp == stamp
    {
        return cached.owner;
    }
    let owner = read_owner(&file);
    OWNERS.with_borrow_mut(|cache| {
        if mtime.max(ctime) <= started_ns - LEASE_OWNER_SETTLED_NS {
            let owner = owner.clone();
            cache.set(project_root, Cached { stamp, owner });
        } else {
            cache.0.remove(project_root);
        }
    });
    owner
}

/// An absolute path into the lease's real checkout, rewritten into the lease.
pub fn redirect_real_checkout_path(project_root: &str, absolute_path: &str) -> Option<String> {
    if !path::is_absolute(absolute_path) {
        return None;
    }
    let owner = lease_owner_root_of(project_root)?;
    let target = path::resolve(&[absolute_path], current_dir);
    // An owner that is the root already ends in the separator.
    let prefix = if owner.ends_with('/') {
        owner.clone()
    } else {
        format!("{owner}/")
    };
    if target != owner && !target.starts_with(&prefix) {
        return None;
    }
    let rel = path::relative(&owner, &target, current_dir);
    Some(if rel.is_empty() { ".".to_owned() } else { rel })
}
