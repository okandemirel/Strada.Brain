//! `fs.readdirSync` and `fs.promises.readdir`: the names libuv gives. On Unix it sorts them by
//! their bytes; on Windows it keeps the order of the file system, as `std::fs::read_dir` does.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// What a `Dirent` says an entry is. A symbolic link is a link, whatever it points to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Directory,
    Symlink,
    Other,
}

impl Kind {
    pub fn of(kind: fs::FileType) -> Self {
        if kind.is_dir() {
            Kind::Directory
        } else if kind.is_symlink() {
            Kind::Symlink
        } else if kind.is_file() {
            Kind::File
        } else {
            Kind::Other
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    /// The name as Node decodes it: bytes that are not UTF-8 become U+FFFD.
    pub name: String,
    /// The name as the file system has it, to open the entry by.
    pub os_name: std::ffi::OsString,
    pub kind: Kind,
}

/// Puts entries read by `std::fs::read_dir` in the order libuv hands them over, by the name
/// `name` gives of each.
pub fn libuv_order<T>(items: &mut [T], name: impl FnMut(&T) -> std::ffi::OsString) {
    if cfg!(not(windows)) {
        items.sort_by_key(name);
    }
}

/// `readdirSync(dir, { withFileTypes: true })`, and the promise form.
pub fn read_dir_sorted(dir: impl AsRef<Path>) -> io::Result<Vec<DirEntry>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(crate::path::named(&dir))? {
        let entry = entry?;
        let os_name = entry.file_name();
        entries.push(DirEntry {
            name: os_name.to_string_lossy().into_owned(),
            kind: Kind::of(entry.file_type()?),
            os_name,
        });
    }
    libuv_order(&mut entries, |entry| entry.os_name.clone());
    Ok(entries)
}

/// One entry of a recursive listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// Relative to the directory listed, which is what `readdir(dir, { recursive: true })`
    /// names it.
    pub relative: PathBuf,
    pub entry: DirEntry,
}

/// `readdirSync(dir, { recursive: true })` and `await readdir(dir, { recursive: true })`, with
/// or without types: breadth first, each directory sorted, and links to directories walked into
/// (a loop ends where the system refuses to follow further). Any directory that cannot be read
/// fails the whole call.
pub fn read_dir_recursive(dir: impl AsRef<Path>) -> io::Result<Vec<Found>> {
    let root = dir.as_ref();
    let mut out: Vec<Found> = Vec::new();
    let mut pending = std::collections::VecDeque::from([PathBuf::new()]);
    while let Some(under) = pending.pop_front() {
        let path = if under.as_os_str().is_empty() {
            root.to_path_buf()
        } else {
            root.join(&under)
        };
        for entry in read_dir_sorted(path)? {
            let relative = under.join(&entry.os_name);
            let descend = entry.kind == Kind::Directory
                || entry.kind == Kind::Symlink
                    && fs::metadata(crate::path::named(&root.join(&relative)))
                        .is_ok_and(|m| m.is_dir());
            if descend {
                pending.push_back(relative.clone());
            }
            out.push(Found { relative, entry });
        }
    }
    Ok(out)
}
