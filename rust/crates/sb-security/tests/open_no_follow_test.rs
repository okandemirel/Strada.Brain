//! `src/security/open-no-follow.test.ts`. `O_NOFOLLOW` is present here: the crate is POSIX
//! only. A link "swapped in" is put there right before the call, and the last tests swap it
//! in from another thread while the calls run.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod paths_common;

use std::fs;
use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use paths_common::*;
use sb_replay::TempDir;
use sb_security::Error;
use sb_security::agents::tools::file_write::write_file_inside_root;
use sb_security::security::open_no_follow::open_no_follow;

struct Fixture {
    _root: TempDir,
    project: String,
    victim: String,
}

fn fixture() -> Fixture {
    let root = TempDir::new().unwrap();
    let project = root.join("project");
    mkdirs(&project);
    let victim = root.join("victim.txt");
    write(&victim, "original");
    Fixture {
        _root: root,
        project,
        victim,
    }
}

/// Swaps `path` for a link to `victim`.
fn swap_in_link(path: &str, victim: &str) {
    // Nothing may be there yet.
    let _ = fs::remove_file(path);
    link(victim, path);
}

fn write_inside(project: &str, target: &str, content: &str, exclusive: bool) -> Result<(), Error> {
    let (project, target, content) = (project.to_owned(), target.to_owned(), content.to_owned());
    on_spine(async move { write_file_inside_root(&project, &target, &content, exclusive).await })
}

/// What `open_no_follow` reads for a caller such as `readRegularFile`.
fn read_no_follow(path: &str) -> Result<String, Error> {
    let path = path.to_owned();
    on_spine(async move {
        let handle = open_no_follow(path, libc::O_RDONLY | libc::O_NONBLOCK, None).await?;
        let mut text = String::new();
        (&*handle).read_to_string(&mut text).unwrap();
        Ok(text)
    })
}

fn code(result: Result<(), Error>) -> Option<String> {
    result.unwrap_err().code().map(str::to_owned)
}

/// Not a case of the original file.
#[test]
fn write_file_inside_root_names_a_nul_in_the_root_before_a_parent_that_is_not_there() {
    let error = write_inside("/ro\0ot", "/no-such-folder/a.txt", "x", false).unwrap_err();
    assert_eq!(
        error.to_string(),
        "The argument 'path' must be a string, Uint8Array, or URL without null bytes. \
         Received '/ro\\x00ot'"
    );
    // One in the parent is still named first.
    let error = write_inside("/ro\0ot", "/pa\0rent/a.txt", "x", false).unwrap_err();
    assert!(error.to_string().ends_with("Received '/pa\\x00rent'"));
}

#[test]
fn write_file_inside_root_refuses_a_link_at_the_target() {
    let f = fixture();
    let at = format!("{}/Assets.cs", f.project);
    link(&f.victim, &at);

    let result = write_inside(&f.project, &at, "class X {}", false);
    assert_eq!(code(result).as_deref(), Some("ELOOP"));
    assert_eq!(read(&f.victim), "original");
}

#[test]
fn write_file_inside_root_refuses_a_link_swapped_in_after_the_check() {
    let f = fixture();
    let file = format!("{}/notes.txt", f.project);
    write(&file, "token = old\n");
    swap_in_link(&file, &f.victim);

    let result = write_inside(&f.project, &file, "token = new\n", false);
    assert_eq!(code(result).as_deref(), Some("ELOOP"));
    assert_eq!(read(&f.victim), "original");
}

#[test]
fn write_file_inside_root_refuses_a_link_where_a_new_file_was_to_be_created() {
    let f = fixture();
    let file = format!("{}/New.cs", f.project);
    swap_in_link(&file, &f.victim);

    let result = write_inside(&f.project, &file, "class New {}", false);
    assert_eq!(code(result).as_deref(), Some("ELOOP"));
    assert_eq!(read(&f.victim), "original");
}

#[test]
fn write_file_inside_root_still_replaces_and_creates_exclusively() {
    let f = fixture();
    let file = format!("{}/Player.cs", f.project);
    write(&file, "a much longer original body\n");
    write_inside(&f.project, &file, "short\n", false).unwrap();
    assert_eq!(read(&file), "short\n");

    let meta = format!("{}/Player.cs.meta", f.project);
    write_inside(&f.project, &meta, "guid: 1\n", true).unwrap();
    assert_eq!(read(&meta), "guid: 1\n");
    let again = write_inside(&f.project, &meta, "guid: 2\n", true);
    assert_eq!(code(again).as_deref(), Some("EEXIST"));
    assert_eq!(read(&meta), "guid: 1\n");
}

#[test]
fn a_read_does_not_go_through_a_link_there_before_or_swapped_in() {
    let f = fixture();
    let linked = format!("{}/link.txt", f.project);
    link(&f.victim, &linked);
    assert_eq!(read_no_follow(&linked).unwrap_err().code(), Some("ELOOP"));

    let file = format!("{}/plain.txt", f.project);
    write(&file, "plain");
    swap_in_link(&file, &f.victim);
    assert_eq!(read_no_follow(&file).unwrap_err().code(), Some("ELOOP"));

    let ok = format!("{}/ok.txt", f.project);
    write(&ok, "fine");
    assert_eq!(read_no_follow(&ok).unwrap(), "fine");
}

#[test]
fn open_no_follow_with_o_trunc_never_empties_a_followed_link() {
    let f = fixture();
    let file = format!("{}/data.bin", f.project);
    write(&file, "bytes");
    swap_in_link(&file, &f.victim);

    let path = file.clone();
    let error = on_spine(async move {
        open_no_follow(path, libc::O_WRONLY | libc::O_TRUNC, None)
            .await
            .map(drop)
            .map_err(|e| e.to_string())
    })
    .unwrap_err();
    assert!(error.contains("symbolic link"), "{error}");
    assert_eq!(read(&f.victim), "original");
}

/// Another thread turns `at` from a file into a link and back, atomically each time, while
/// `call` runs; it runs until it has been refused and has succeeded a few times.
fn under_swapping(f: &Fixture, at: &str, call: impl Fn() -> Result<(), Error>) {
    write(at, "body");
    let stop = Arc::new(AtomicBool::new(false));
    let swapper = {
        let (stop, at, victim) = (stop.clone(), at.to_owned(), f.victim.clone());
        thread::spawn(move || {
            let next = format!("{at}.next");
            while !stop.load(Ordering::Relaxed) {
                link(&victim, &next);
                fs::rename(&next, &at).unwrap();
                thread::yield_now();
                write(&next, "body");
                fs::rename(&next, &at).unwrap();
                thread::yield_now();
            }
        })
    };
    let (mut refused, mut done) = (0, 0);
    for round in 0..200_000 {
        if round >= 3000 && refused > 20 && done > 20 {
            break;
        }
        match call() {
            Ok(()) => done += 1,
            // Tolerated on macOS, where these have not been run: a name being renamed over.
            Err(e) if cfg!(target_os = "macos") && e.code() == Some("ENOENT") => {}
            Err(e) => {
                assert_eq!(e.code(), Some("ELOOP"), "{e}");
                refused += 1;
            }
        }
        assert_eq!(read(&f.victim), "original");
    }
    stop.store(true, Ordering::Relaxed);
    swapper.join().unwrap();
    assert!(refused > 0 && done > 0, "refused {refused}, done {done}");
}

#[test]
fn a_write_never_reaches_a_link_swapped_in_while_it_runs() {
    let f = fixture();
    let file = format!("{}/raced.txt", f.project);
    under_swapping(&f, &file, || write_inside(&f.project, &file, "new", false));
}

#[test]
fn a_read_never_goes_through_a_link_swapped_in_while_it_runs() {
    let f = fixture();
    let file = format!("{}/raced.txt", f.project);
    under_swapping(&f, &file, || {
        read_no_follow(&file).map(|text| assert_eq!(text, "body"))
    });
}
