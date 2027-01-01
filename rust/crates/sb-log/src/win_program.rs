//! libuv's search for the program a spawn names on Windows (`deps/uv/src/win/process.c`), for
//! `sb-proc` and for what lies below it. The search is text only, so it is tested on every
//! platform (in `sb-proc`, beside the rest of libuv's spawn).

// The lengths here are byte indexes into the text.
#![allow(clippy::disallowed_methods)]

#[cfg(windows)]
use std::io;

#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, GetFileAttributesW, INVALID_FILE_ATTRIBUTES,
};
#[cfg(windows)]
use windows_sys::Win32::System::Environment::NeedCurrentDirectoryForExePathW;

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(text)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// `search_path_join_test`.
fn joined(dir: &str, name: &str, ext: &str, cwd: &str) -> String {
    let separator = |c: Option<char>| matches!(c, Some('\\' | '/'));
    let mut chars = dir.chars();
    let (first, second, third) = (chars.next(), chars.next(), chars.next());
    let mut dir = dir;
    let cwd: &str = if third.is_some() && separator(first) && separator(second) {
        ""
    } else if separator(first) {
        cwd.get(..2).unwrap_or(cwd)
    } else if second == Some(':') && !separator(third) {
        // `D:some\file`: the working directory where it is on that drive.
        let same = cwd
            .get(..2)
            .zip(dir.get(..2))
            .is_some_and(|(a, b)| sb_js::to_upper_case(a) == sb_js::to_upper_case(b));
        if same {
            dir = dir.get(2..).unwrap_or_default();
            cwd
        } else {
            ""
        }
    } else if third.is_some() && second == Some(':') {
        ""
    } else {
        cwd
    };
    let mut out = cwd.to_owned();
    if !out.is_empty() && !out.ends_with(['\\', '/', ':']) {
        out.push('\\');
    }
    out.push_str(dir);
    if !dir.is_empty() && !out.ends_with(['\\', '/', ':']) {
        out.push('\\');
    }
    out.push_str(name);
    if !ext.is_empty() {
        if !name.is_empty() && !out.ends_with('.') {
            out.push('.');
        }
        out.push_str(ext);
    }
    out
}

/// `path_search_walk_ext`: the name itself where it has an extension, then `.com`, then `.exe`.
fn walk_extensions(
    dir: &str,
    name: &str,
    cwd: &str,
    has_extension: bool,
    is_file: &dyn Fn(&str) -> bool,
) -> Option<String> {
    has_extension
        .then_some("")
        .into_iter()
        .chain(["com", "exe"])
        .map(|ext| joined(dir, name, ext, cwd))
        .find(|candidate| is_file(candidate))
}

/// The folders of a `PATH` value, as `search_path` slices it: a quoted one may hold `;`.
fn folders(path: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = path;
    while !rest.is_empty() {
        let after_quote = match rest.chars().next() {
            Some(quote @ ('"' | '\'')) => rest
                .get(1..)
                .and_then(|inside| inside.find(quote))
                .map_or(rest.len(), |at| at + 1),
            _ => 0,
        };
        let end = rest
            .get(after_quote..)
            .and_then(|tail| tail.find(';'))
            .map_or(rest.len(), |at| after_quote + at);
        let mut folder = rest.get(..end).unwrap_or_default();
        rest = rest.get(end + 1..).unwrap_or_default();
        if folder.is_empty() {
            continue;
        }
        folder = folder.strip_prefix(['"', '\'']).unwrap_or(folder);
        folder = folder.strip_suffix(['"', '\'']).unwrap_or(folder);
        out.push(folder);
    }
    out
}

/// `search_path`. `look_in_cwd` is `NeedCurrentDirectoryForExePathW`.
#[must_use]
pub fn search_path(
    file: &str,
    cwd: &str,
    path: Option<&str>,
    look_in_cwd: bool,
    is_file: &dyn Fn(&str) -> bool,
) -> Option<String> {
    if file.is_empty() || file == "." {
        return None;
    }
    let name_at = file.rfind(['\\', '/', ':']).map_or(0, |at| at + 1);
    let (dir, name) = file.split_at_checked(name_at)?;
    let has_extension = name.find('.').is_some_and(|dot| dot + 1 < name.len());
    if !dir.is_empty() {
        return walk_extensions(dir, name, cwd, has_extension, is_file);
    }
    if look_in_cwd && let Some(found) = walk_extensions("", file, cwd, has_extension, is_file) {
        return Some(found);
    }
    folders(path?)
        .into_iter()
        .find_map(|folder| walk_extensions(folder, file, cwd, has_extension, is_file))
}

/// Whether `search_path` takes `path`: something is there that is not a directory.
#[cfg(windows)]
#[must_use]
#[allow(unsafe_code)]
pub fn is_file(path: &str) -> bool {
    // SAFETY: the path is null-terminated.
    let attributes = unsafe { GetFileAttributesW(wide(path).as_ptr()) };
    attributes != INVALID_FILE_ATTRIBUTES && attributes & FILE_ATTRIBUTE_DIRECTORY == 0
}

/// A `std::process::Command` of the program Node would start for `file`, `path` being the
/// child's `PATH`. `std` alone looks beside this program and in the system's folder before the
/// `PATH`, never in the working directory, and for `.exe` only.
///
/// # Errors
///
/// `ENOENT` where Node finds none.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn std_command(
    file: &str,
    cwd: Option<&str>,
    path: Option<&str>,
) -> io::Result<std::process::Command> {
    let cwd = match cwd {
        Some(cwd) => cwd.to_owned(),
        None => std::env::current_dir()?.to_string_lossy().into_owned(),
    };
    // SAFETY: the name is an empty null-terminated string.
    let look_in_cwd = unsafe { NeedCurrentDirectoryForExePathW(wide("").as_ptr()) } != 0;
    let look = |look_in_cwd| search_path(file, &cwd, path, look_in_cwd, &is_file);
    let found = look(look_in_cwd).ok_or_else(|| crate::node_fs::node_error("ENOENT"))?;
    // `std` finds an `.exe` on a `PATH` it is given, and the child then sees the name it was
    // called by.
    let name = found.rsplit('\\').next().unwrap_or_default();
    let finds = match file.contains('.') {
        true => name == file && file.to_ascii_lowercase().ends_with(".exe"),
        false => name.strip_suffix(".exe") == Some(file),
    };
    let by_name = finds && Some(&found) == look(false).as_ref();
    let mut command = std::process::Command::new(if by_name { file } else { &found });
    crate::runtime_paths::apply_env(&mut command);
    if by_name && let Some(path) = path {
        command.env("PATH", path);
    }
    Ok(command)
}
