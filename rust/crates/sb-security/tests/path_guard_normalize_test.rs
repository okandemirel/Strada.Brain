//! `src/security/path-guard-normalize.test.ts`.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use sb_security::security::path_guard::{NormalizedPath, PathApi, normalize_tool_path_input};

fn win32(root: &str, input: &str) -> NormalizedPath {
    normalize_tool_path_input(root, input, PathApi::Win32)
}

fn posix(root: &str, input: &str) -> NormalizedPath {
    normalize_tool_path_input(root, input, PathApi::Posix)
}

fn inside(path: &str) -> NormalizedPath {
    Ok(path.to_owned())
}

#[test]
fn maps_an_absolute_in_project_windows_path_to_a_relative_one() {
    let root = r"C:\proj";
    assert_eq!(win32(root, r"C:\proj\Game.csproj"), inside("Game.csproj"));
    assert_eq!(
        win32(root, r"c:\Proj\src\Game.csproj"),
        inside(r"src\Game.csproj")
    );
    assert_eq!(
        win32(root, "C:/proj/src/Game.csproj"),
        inside(r"src\Game.csproj")
    );
    assert_eq!(win32(&format!("{root}\\"), r"C:\proj"), inside("."));
}

#[test]
fn still_refuses_an_absolute_path_outside_the_project() {
    for outside in [
        r"C:\proj-evil\x.csproj",
        r"D:\proj\x.csproj",
        r"C:\x.csproj",
    ] {
        assert!(win32(r"C:\proj", outside).is_err(), "{outside}");
    }
    for outside in ["/proj-evil/x.csproj", "/x.csproj"] {
        assert!(posix("/proj", outside).is_err(), "{outside}");
    }
}

#[test]
fn keeps_the_posix_behaviour() {
    assert_eq!(
        posix("/proj", "/proj/src/Game.csproj"),
        inside("src/Game.csproj")
    );
    assert_eq!(posix("/proj/", "/proj"), inside("."));
    assert_eq!(
        posix("/proj", "./src//Game.csproj"),
        inside("src/Game.csproj")
    );
    // A relative path is left for validatePath to confine.
    assert_eq!(posix("/proj", "../x"), inside("../x"));
}
