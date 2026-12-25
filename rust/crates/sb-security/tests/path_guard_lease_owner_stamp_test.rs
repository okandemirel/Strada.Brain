//! `src/security/path-guard-lease-owner-stamp.test.ts`. The stamps are the file system's own
//! and `stat` has no stand-in: a "settled" owner file is one read with the runtime's clock
//! moved two hours on.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod paths_common;

use std::fs::{self, File};
use std::os::unix::fs::MetadataExt;
use std::time::{Duration, SystemTime};

use paths_common::*;
use sb_replay::TempDir;
use sb_security::security::path_guard::{
    PATH_GUARD_CACHE_MAX_ROOTS, lease_owner_root_of, path_guard_cache_sizes,
    redirect_real_checkout_path,
};

const OWNER: &str = ".strada-lease-owner.json";
// Two checkouts whose owner records are the same size.
const GAME_A: &str = "/Users/x/GameA";
const GAME_B: &str = "/Users/x/GameB";
const HOUR: Duration = Duration::from_secs(3600);

/// Runs `body` two hours from now by the runtime's clock.
fn later(body: impl FnOnce() + 'static) {
    on_spine(async move {
        sb_rt::use_virtual_time();
        sb_rt::sleep(7_200_000.0).await;
        body();
    });
}

fn set_mtime(file: &str, to: SystemTime) {
    let handle = File::options().write(true).open(file).unwrap();
    handle.set_modified(to).unwrap();
}

fn ctime(file: &str) -> (i64, i64) {
    let stat = fs::metadata(file).unwrap();
    (stat.ctime(), stat.ctime_nsec())
}

fn owners_held() -> usize {
    path_guard_cache_sizes().1
}

#[test]
fn names_the_new_checkout_when_rewritten_at_the_same_size_at_once() {
    let lease = TempDir::new().unwrap();
    let root = lease.path();
    write(&lease.join(OWNER), &owner_record(GAME_A));
    assert_eq!(lease_owner_root_of(&root).as_deref(), Some(GAME_A));
    // A file this fresh is not remembered, so its stamps vouch for nothing.
    assert_eq!(owners_held(), 0);
    write(&lease.join(OWNER), &owner_record(GAME_B));
    assert_eq!(lease_owner_root_of(&root).as_deref(), Some(GAME_B));
    assert_eq!(
        redirect_real_checkout_path(&root, &format!("{GAME_B}/Assets/a.cs")).as_deref(),
        Some("Assets/a.cs")
    );
    assert_eq!(
        redirect_real_checkout_path(&root, &format!("{GAME_A}/Assets/a.cs")),
        None
    );
}

#[test]
fn reads_a_settled_owner_file_again_when_its_ctime_moved() {
    let lease = TempDir::new().unwrap();
    later(move || {
        let (root, file) = (lease.path(), lease.join(OWNER));
        let old = SystemTime::now() - HOUR;
        write(&file, &owner_record(GAME_A));
        set_mtime(&file, old);
        assert_eq!(lease_owner_root_of(&root).as_deref(), Some(GAME_A));
        assert_eq!(owners_held(), 1);
        let first = ctime(&file);
        // Stamps are coarse: write until this one differs.
        loop {
            write(&file, &owner_record(GAME_B));
            set_mtime(&file, old);
            if ctime(&file) != first {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(lease_owner_root_of(&root).as_deref(), Some(GAME_B));
    });
}

#[test]
fn judges_a_copied_owner_file_by_its_ctime() {
    // An old mtime on a file made just now.
    let lease = TempDir::new().unwrap();
    let (root, file) = (lease.path(), lease.join(OWNER));
    let old = SystemTime::now() - 2 * HOUR;
    write(&file, &owner_record(GAME_A));
    set_mtime(&file, old);
    assert_eq!(lease_owner_root_of(&root).as_deref(), Some(GAME_A));
    assert_eq!(owners_held(), 0);
    write(&file, &owner_record(GAME_B));
    set_mtime(&file, old);
    assert_eq!(lease_owner_root_of(&root).as_deref(), Some(GAME_B));
}

#[test]
fn reads_a_settled_owner_file_again_when_its_size_changed() {
    let lease = TempDir::new().unwrap();
    later(move || {
        let (root, file) = (lease.path(), lease.join(OWNER));
        let old = SystemTime::now() - 2 * HOUR;
        write(&file, &owner_record(GAME_A));
        set_mtime(&file, old);
        assert_eq!(lease_owner_root_of(&root).as_deref(), Some(GAME_A));
        assert_eq!(owners_held(), 1);
        let longer = "/Users/x/GameA-next";
        write(&file, &owner_record(longer));
        set_mtime(&file, old);
        assert_eq!(lease_owner_root_of(&root).as_deref(), Some(longer));
    });
}

#[test]
fn reads_a_settled_owner_file_again_when_another_file_replaced_it() {
    let lease = TempDir::new().unwrap();
    later(move || {
        let (root, file) = (lease.path(), lease.join(OWNER));
        let old = SystemTime::now() - 2 * HOUR;
        write(&file, &owner_record(GAME_A));
        set_mtime(&file, old);
        assert_eq!(lease_owner_root_of(&root).as_deref(), Some(GAME_A));
        assert_eq!(owners_held(), 1);
        let next = format!("{file}.tmp");
        write(&next, &owner_record(GAME_B));
        set_mtime(&next, old);
        fs::rename(&next, &file).unwrap();
        assert_eq!(lease_owner_root_of(&root).as_deref(), Some(GAME_B));
    });
}

#[test]
fn still_serves_a_settled_unchanged_owner_file_from_memory() {
    let lease = TempDir::new().unwrap();
    later(move || {
        let (root, file) = (lease.path(), lease.join(OWNER));
        write(&file, &owner_record(GAME_A));
        assert_eq!(owners_held(), 0);
        assert_eq!(lease_owner_root_of(&root).as_deref(), Some(GAME_A));
        assert_eq!(owners_held(), 1);
        assert_eq!(lease_owner_root_of(&root).as_deref(), Some(GAME_A));
        assert_eq!(
            redirect_real_checkout_path(&root, &format!("{GAME_A}/Assets/a.cs")).as_deref(),
            Some("Assets/a.cs")
        );
        assert_eq!(owners_held(), 1);
    });
}

/// The same, seen from outside: Linux tells who opened a file.
#[cfg(target_os = "linux")]
#[test]
fn does_not_open_a_settled_unchanged_owner_file_again() {
    let lease = TempDir::new().unwrap();
    later(move || {
        let (root, file) = (lease.path(), lease.join(OWNER));
        write(&file, &owner_record(GAME_A));
        assert_eq!(lease_owner_root_of(&root).as_deref(), Some(GAME_A));
        let opens = opens::Watch::on(&file);
        assert_eq!(lease_owner_root_of(&root).as_deref(), Some(GAME_A));
        assert_eq!(
            redirect_real_checkout_path(&root, &format!("{GAME_A}/Assets/a.cs")).as_deref(),
            Some("Assets/a.cs")
        );
        assert!(!opens.seen());
        fs::read(&file).unwrap();
        assert!(opens.seen(), "the watch sees an open");
    });
}

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
mod opens {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    pub struct Watch(OwnedFd);

    impl Watch {
        pub fn on(path: &str) -> Watch {
            let path = CString::new(path).unwrap();
            // SAFETY: no pointers; the descriptor returned is new and owned here.
            let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
            assert!(fd >= 0);
            // SAFETY: `fd` is open and nothing else owns it.
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            // SAFETY: `path` is a NUL-terminated string that outlives the call.
            let added =
                unsafe { libc::inotify_add_watch(fd.as_raw_fd(), path.as_ptr(), libc::IN_OPEN) };
            assert!(added >= 0);
            Watch(fd)
        }

        /// Whether the file was opened since the last answer.
        pub fn seen(&self) -> bool {
            let mut events = [0u8; 4096];
            // SAFETY: the buffer is writable for the length given.
            let n =
                unsafe { libc::read(self.0.as_raw_fd(), events.as_mut_ptr().cast(), events.len()) };
            n > 0
        }
    }
}

#[test]
fn remembers_settled_owners_and_no_more_than_the_bound() {
    let lease = TempDir::new().unwrap();
    later(move || {
        for i in 0..PATH_GUARD_CACHE_MAX_ROOTS + 20 {
            let root = lease.join(&format!("task-{i:x}"));
            mkdirs(&root);
            write(&format!("{root}/{OWNER}"), &owner_record(GAME_A));
            assert_eq!(lease_owner_root_of(&root).as_deref(), Some(GAME_A));
        }
        assert_eq!(owners_held(), PATH_GUARD_CACHE_MAX_ROOTS);
    });
}
