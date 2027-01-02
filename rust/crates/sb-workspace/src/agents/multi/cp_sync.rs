//! `cpSync(src, dest, { recursive: true, force: true, verbatimSymlinks: true, filter })`, as
//! `node:fs` of the original's runtime does it: the filter first, the checks of the two paths,
//! then the entry itself.

use std::fs;
use std::io;

use sb_js::path;
use sb_log::node_fs;
use sb_rt::common::rename::FsError;

use crate::error::Result;
use crate::fsx;

/// Whether an entry is copied; it may throw.
pub(crate) type Filter<'a> = &'a dyn Fn(&str) -> Result<bool>;

fn refused(code: &str, message: String) -> FsError {
    FsError {
        code: code.to_owned(),
        message,
    }
}

/// `lstatSync(file, { throwIfNoEntry: false })`.
fn lstat_or_none(file: &str) -> std::result::Result<Option<fs::Metadata>, FsError> {
    match fs::symlink_metadata(file) {
        Ok(found) => Ok(Some(found)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(fsx::error(&e, "lstat", file)),
    }
}

fn lstat(file: &str) -> std::result::Result<fs::Metadata, FsError> {
    fs::symlink_metadata(file).map_err(|e| fsx::error(&e, "lstat", file))
}

pub(crate) fn cp_sync(src: &str, dest: &str, filter: Filter<'_>) -> Result<()> {
    if !filter(src)? {
        return Ok(());
    }
    check_paths(src, dest)?;
    copy_entry(src, dest, filter)
}

/// What the runtime refuses before it copies, and the folders it makes above `dest`.
fn check_paths(src: &str, dest: &str) -> Result<()> {
    let from = lstat(src)?;
    let to = lstat_or_none(dest)?;
    let kind = from.file_type();
    if let Some(to) = &to {
        let same = || -> io::Result<bool> {
            Ok(node_fs::identity(&from, src)? == node_fs::identity(to, dest)?)
        };
        if same().map_err(|e| fsx::error(&e, "stat", src))? {
            let message = format!("src and dest cannot be the same {dest}");
            return Err(refused("ERR_FS_CP_EINVAL", message).into());
        }
        if kind.is_dir() && !to.is_dir() {
            let message = format!("Cannot overwrite non-directory {dest} with directory {src}");
            return Err(refused("ERR_FS_CP_DIR_TO_NON_DIR", message).into());
        }
        if !kind.is_dir() && to.is_dir() {
            let message = format!("Cannot overwrite directory {dest} with non-directory {src}");
            return Err(refused("ERR_FS_CP_NON_DIR_TO_DIR", message).into());
        }
    }
    if kind.is_dir() && dest.starts_with(&format!("{src}{}", path::SEP)) {
        let message = format!("Cannot copy {src}/ to a subdirectory of self {dest}");
        return Err(refused("ERR_FS_CP_EINVAL", message).into());
    }
    // Windows has neither in its file system.
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt as _;
        if kind.is_socket() {
            let message = format!("Cannot copy a socket file: {dest}");
            return Err(refused("ERR_FS_CP_SOCKET", message).into());
        }
        if kind.is_fifo() {
            let message = format!("Cannot copy a FIFO pipe: {dest}");
            return Err(refused("ERR_FS_CP_FIFO_PIPE", message).into());
        }
    }
    fsx::make_dirs(&path::dirname(dest))?;
    Ok(())
}

fn copy_entry(src: &str, dest: &str, filter: Filter<'_>) -> Result<()> {
    let from = lstat(src)?;
    let to = lstat_or_none(dest)?;
    if from.is_dir() {
        let made = to.is_none();
        if made {
            fs::create_dir(dest).map_err(|e| fsx::error(&e, "mkdir", dest))?;
        }
        let copied = copy_children(src, dest, filter);
        // In a `finally`: a folder that was made gets its mode even when an entry failed.
        if made {
            set_mode(dest, &from)?;
        }
        return copied;
    }
    if from.file_type().is_symlink() {
        return copy_link(to.is_some(), src, dest);
    }
    // Below the folder asked for, the runtime's walk has no branch for either.
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt as _;
        if from.file_type().is_socket() || from.file_type().is_fifo() {
            let message = "Unreachable code\nThis is caused by either a bug in Node.js or incorrect usage of Node.js internals.\nPlease open an issue with this stack trace at https://github.com/nodejs/node/issues\n";
            return Err(refused("ERR_INTERNAL_ASSERTION", message.to_owned()).into());
        }
    }
    if to.is_some() {
        node_fs::remove_file(dest).map_err(|e| fsx::error(&e, "unlink", dest))?;
    }
    fsx::copy_file(src, dest)?;
    set_mode(dest, &from)
}

fn set_mode(dest: &str, like: &fs::Metadata) -> Result<()> {
    fs::set_permissions(dest, like.permissions()).map_err(|e| fsx::error(&e, "chmod", dest))?;
    Ok(())
}

fn copy_children(src: &str, dest: &str, filter: Filter<'_>) -> Result<()> {
    // `opendirSync` reads in the file system's order.
    let entries = fs::read_dir(src).map_err(|e| fsx::error(&e, "opendir", src))?;
    for entry in entries {
        let name = entry
            .map_err(|e| fsx::error(&e, "scandir", src))?
            .file_name()
            .to_string_lossy()
            .into_owned();
        let from = path::join(&[src, &name]);
        if filter(&from)? {
            copy_entry(&from, &path::join(&[dest, &name]), filter)?;
        }
    }
    Ok(())
}

/// `isSrcSubdir(src, dest)`.
fn is_src_subdir(src: &str, dest: &str) -> bool {
    let (src, dest) = (fsx::resolve(&[src]), fsx::resolve(&[dest]));
    let dest: Vec<&str> = dest
        .split(path::SEP)
        .filter(|part| !part.is_empty())
        .collect();
    src.split(path::SEP)
        .filter(|part| !part.is_empty())
        .enumerate()
        .all(|(i, part)| dest.get(i) == Some(&part))
}

fn read_link(file: &str) -> std::result::Result<String, FsError> {
    let to = fs::read_link(file).map_err(|e| fsx::error(&e, "readlink", file))?;
    Ok(to.to_string_lossy().into_owned())
}

fn link(to: &str, at: &str) -> Result<()> {
    node_fs::symlink(to, at).map_err(|e| fsx::error2(&e, "symlink", to, at))?;
    Ok(())
}

fn copy_link(dest_exists: bool, src: &str, dest: &str) -> Result<()> {
    let target = read_link(src)?;
    let src_is_dir = fs::metadata(src).is_ok_and(|found| found.is_dir());
    if !dest_exists {
        return link(&target, dest);
    }
    let mut there = match fs::read_link(dest) {
        Ok(there) => there.to_string_lossy().into_owned(),
        Err(e) if e.kind() == io::ErrorKind::InvalidInput => return link(&target, dest),
        Err(e) => return Err(fsx::error(&e, "readlink", dest).into()),
    };
    if !path::is_absolute(&there) {
        there = fsx::resolve(&[&path::dirname(dest), &there]);
    }
    if src_is_dir && is_src_subdir(&target, &there) {
        let message = format!("cannot copy {target} to a subdirectory of self {there}");
        return Err(refused("EINVAL", message).into());
    }
    let dest_is_dir = fs::metadata(dest)
        .map_err(|e| fsx::error(&e, "stat", dest))?
        .is_dir();
    if dest_is_dir && is_src_subdir(&there, &target) {
        let message = format!("cannot overwrite {there} with {target}");
        return Err(refused("EINVAL", message).into());
    }
    node_fs::remove_file(dest).map_err(|e| fsx::error(&e, "unlink", dest))?;
    link(&target, dest)
}

#[cfg(all(test, unix))]
#[path = "cp_sync_tests.rs"]
mod tests;
