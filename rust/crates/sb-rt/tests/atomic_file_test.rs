//! `src/common/atomic-file.test.ts`.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;

use sb_js::date;
use sb_replay::TempDir;
use sb_rt::common::atomic_file::{
    AtomicWriteOptions, corrupt_file_path, move_aside_corrupt_file, move_aside_corrupt_file_sync,
    write_file_atomic, write_file_atomic_sync,
};
use sb_rt::common::rename::{self, FsError};
use sb_rt::{start, try_all};

/// Makes the next renames fail as Windows does when another process holds the target open.
fn rename_faults(codes: &[&str]) -> Rc<RefCell<Vec<String>>> {
    let codes: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(
        codes.iter().map(|c| (*c).to_owned()).collect(),
    ));
    let queue = codes.clone();
    rename::set_stand_in(Some(Box::new(move |from, to| {
        let mut queue = queue.borrow_mut();
        if queue.is_empty() {
            return rename::system_rename(from, to);
        }
        let code = queue.remove(0);
        Err(FsError {
            message: format!("{code}: simulated"),
            code,
        })
    })));
    codes
}

fn names(dir: &TempDir) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn run(test: impl Future<Output = ()> + 'static) {
    sb_rt::run(test).unwrap();
    rename::set_stand_in(None);
}

const PLAIN: AtomicWriteOptions = AtomicWriteOptions { mode: None };

#[test]
fn replaces_the_target_and_leaves_no_temp_file() {
    run(async {
        let dir = TempDir::new().unwrap();
        let target = dir.join("data.json");
        fs::write(&target, "old").unwrap();
        write_file_atomic(&target, b"new", PLAIN).await.unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "new");
        assert_eq!(names(&dir), ["data.json"]);
    });
}

#[test]
fn gives_concurrent_writers_their_own_temp_files_so_the_result_is_one_whole_payload() {
    run(async {
        let dir = TempDir::new().unwrap();
        let target = dir.join("graph.canvas");
        let payloads: Vec<String> = (0..8)
            .map(|i| format!(r#"{{"writer":{i},"fill":"{}"}}"#, "x".repeat(600_000)))
            .collect();
        let writers = payloads
            .iter()
            .map(|payload| {
                let (target, payload) = (target.clone(), payload.clone());
                start(async move {
                    write_file_atomic(&target, payload.as_bytes(), PLAIN)
                        .await
                        .map_err(|e| e.to_string())
                })
            })
            .collect();
        try_all(writers).await.unwrap();
        assert!(payloads.contains(&fs::read_to_string(&target).unwrap()));
        assert_eq!(names(&dir), ["graph.canvas"]);
    });
}

#[test]
fn retries_a_rename_that_fails_transiently_windows_eperm_ebusy() {
    run(async {
        sb_rt::use_virtual_time();
        let dir = TempDir::new().unwrap();
        let target = dir.join("memory.json");
        let left = rename_faults(&["EPERM", "EBUSY", "EACCES"]);
        write_file_atomic(&target, b"saved", PLAIN).await.unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "saved");
        assert!(left.borrow().is_empty());
    });
}

#[test]
fn gives_up_on_a_persistent_failure_keeps_the_old_file_and_removes_its_temp_file() {
    run(async {
        let dir = TempDir::new().unwrap();
        let target = dir.join("memory.json");
        fs::write(&target, "old").unwrap();
        rename_faults(&["EXDEV"]);
        let error = write_file_atomic(&target, b"new", PLAIN).await.unwrap_err();
        assert_eq!(error.code(), Some("EXDEV"));
        assert_eq!(fs::read_to_string(&target).unwrap(), "old");
        assert_eq!(names(&dir), ["memory.json"]);
    });
}

#[test]
fn writes_binary_data_retrying_a_transient_rename_failure() {
    let dir = TempDir::new().unwrap();
    let target = dir.join("vectors.bin");
    rename_faults(&["EBUSY"]);
    write_file_atomic_sync(&target, &[1, 2, 3, 4], PLAIN).unwrap();
    rename::set_stand_in(None);
    assert_eq!(fs::read(&target).unwrap(), [1, 2, 3, 4]);
    assert_eq!(names(&dir), ["vectors.bin"]);
}

#[test]
fn renames_the_file_to_path_corrupt_timestamp_with_no_colon_in_the_name() {
    run(async {
        let dir = TempDir::new().unwrap();
        let target = dir.join("memory.json");
        fs::write(&target, "{trunc").unwrap();
        let aside = move_aside_corrupt_file(&target).await.unwrap().unwrap();
        assert!(aside.starts_with(&format!("{target}.corrupt-")));
        assert!(!aside.strip_prefix(&dir.path()).unwrap().contains(':'));
        assert_eq!(fs::read_to_string(&aside).unwrap(), "{trunc");
    });
}

#[test]
fn returns_null_when_the_file_cannot_be_moved_sync_variant_too() {
    run(async {
        let dir = TempDir::new().unwrap();
        let missing = dir.join("missing.json");
        assert_eq!(move_aside_corrupt_file(&missing).await.unwrap(), None);
        assert_eq!(move_aside_corrupt_file_sync(&missing).unwrap(), None);
    });
}

#[test]
fn formats_the_timestamp_predictably() {
    let at = date::parse("2026-09-25T10:11:12.345Z");
    assert_eq!(
        corrupt_file_path("/x/memory.json", at).unwrap(),
        "/x/memory.json.corrupt-2026-09-25T10-11-12-345Z"
    );
}

/// To Node `a.txt.` is another file than `a.txt`, and a mode without the owner's write bit makes
/// a read-only file.
#[cfg(windows)]
#[test]
fn names_and_modes_are_those_node_gives_on_windows() {
    let dir = TempDir::new().unwrap();
    let (plain, dotted) = (dir.join("a.txt"), dir.join("a.txt."));
    fs::write(&plain, "old").unwrap();
    let options = AtomicWriteOptions { mode: Some(0o400) };
    write_file_atomic_sync(&dotted, b"new", options).unwrap();
    assert_eq!(fs::read_to_string(&plain).unwrap(), "old");
    let written = sb_log::node_fs::named(&dotted);
    assert_eq!(fs::read_to_string(&written).unwrap(), "new");
    let mode = sb_log::node_fs::mode_of(&fs::metadata(&written).unwrap());
    sb_log::node_fs::set_mode(&dotted, 0o600).unwrap();
    assert_eq!(mode & 0o777, 0o444);
}
