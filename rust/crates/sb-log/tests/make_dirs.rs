//! `mkdirSync(path, { recursive: true })` where a directory cannot be made, as Node 26.15.0
//! answers it.

use std::fs;
use std::path::Path;

use sb_log::node_fs::{make_dirs_promised, make_dirs_with_mode, reason, symlink};

fn code(path: &str) -> String {
    match make_dirs_with_mode(Path::new(path), 0o700) {
        Ok(()) => "ok".to_owned(),
        Err(e) => reason(&e).split(':').next().unwrap_or_default().to_owned(),
    }
}

#[test]
fn a_file_or_a_dangling_link_in_the_way_and_the_root() {
    let dir = std::env::temp_dir().join(format!("sb-log-mkdirp-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir(&dir).expect("a folder");
    let at = |name: &str| format!("{}/{name}", dir.display());
    fs::write(at("f"), "").expect("a file");
    symlink("nowhere", &at("dangle")).expect("a link");

    assert_eq!(code(&at("f")), "EEXIST");
    assert_eq!(code(&at("f/a")), "ENOTDIR");
    assert_eq!(code(&at("f/a/b")), "ENOTDIR");
    assert_eq!(code(&at("dangle")), "ENOENT");
    assert_eq!(code(&at("dangle/a")), "ENOENT");
    assert_eq!(code(&at("dangle/a/b")), "ENOENT");
    assert_eq!(code(&at("nope/..")), "ok");
    assert_eq!(code(&at("x/y/z")), "ok");
    // The root of a drive is refused to every `mkdir`, and Node passes that on.
    assert_eq!(code("/"), if cfg!(windows) { "EPERM" } else { "ok" });
    fs::remove_dir_all(&dir).expect("removed");
}

/// `/proc` exists and refuses every `mkdir` with `ENOENT`.
#[cfg(target_os = "linux")]
#[test]
fn a_parent_that_exists_and_takes_no_folder_ends_with_enoent() {
    assert_eq!(code("/proc/nope"), "ENOENT");
    assert_eq!(code("/proc/nope/x"), "ENOENT");
    assert_eq!(code("/proc/nope/x/y"), "ENOENT");
    assert_eq!(code("/proc/self/nope/x"), "ENOENT");
}

/// `mkdir(path, { recursive: true })` of `fs/promises`, which names the folder it stopped at.
#[test]
fn the_asynchronous_call_names_where_it_stopped() {
    let dir = std::env::temp_dir().join(format!("sb-log-mkdirp-async-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir(&dir).expect("a folder");
    let at = |name: &str| format!("{}/{name}", dir.display());
    fs::write(at("f"), "").expect("a file");
    symlink("nowhere", &at("dangle")).expect("a link");
    symlink("loop", &at("loop")).expect("a link");

    for (path, refused) in [
        ("f", Some(("EEXIST", "f"))),
        // Below a file Windows says `ENOENT`, so the walk goes up to the file and stops there.
        (
            "f/a/b",
            Some(("ENOTDIR", if cfg!(windows) { "f" } else { "f/a/b" })),
        ),
        ("dangle", Some(("ENOENT", "dangle"))),
        ("dangle/a/b", Some(("ENOTDIR", "dangle"))),
        ("loop", Some(("ELOOP", "loop"))),
        ("loop/a", Some(("ELOOP", "loop/a"))),
        ("x/y/z", None),
    ] {
        let path = at(path);
        let stopped = make_dirs_promised(&path, 0o777).err().map(|(e, stopped)| {
            let code = reason(&e).split(':').next().unwrap_or_default().to_owned();
            (code, stopped)
        });
        // On Windows Node names the folder as it asked the system for it.
        let shown = |stopped: &str| match cfg!(windows) {
            true => at(stopped).replace('/', "\\"),
            false => at(stopped),
        };
        let refused = refused.map(|(code, stopped)| (code.to_owned(), shown(stopped)));
        assert_eq!(stopped, refused);
    }
    fs::remove_dir_all(&dir).expect("removed");
}

#[cfg(target_os = "linux")]
#[test]
fn the_asynchronous_call_ends_under_proc() {
    for path in ["/proc/nope", "/proc/nope/x/y"] {
        let (e, stopped) = make_dirs_promised(path, 0o777).expect_err("refused");
        assert_eq!(reason(&e), "ENOENT: no such file or directory");
        assert_eq!(stopped, "/proc/nope");
    }
}
