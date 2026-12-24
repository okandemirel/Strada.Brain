//! The calls of `node:fs` this crate makes, failing with Node's words, and the containment
//! rules of a restore: a destination is inside its root on disk, not only by spelling.

use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::fs::{self, File, Metadata, OpenOptions, Permissions};
use std::hash::BuildHasher;
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use sb_js::path;
use sha2::{Digest, Sha256};

use crate::Error;

fn on_path(error: &io::Error, syscall: &str, file: &str) -> Error {
    if file.contains('\0') {
        return Error::null_byte_path("path", file);
    }
    Error::system(error, &format!("{syscall} '{file}'"))
}

fn on_two(error: &io::Error, syscall: &str, from: &str, to: &str) -> Error {
    // Only a copy is reached with a NUL, and only in its destination.
    if to.contains('\0') {
        return Error::null_byte_path("dest", to);
    }
    Error::system(error, &format!("{syscall} '{from}' -> '{to}'"))
}

pub(crate) fn cwd() -> String {
    sb_log::runtime_paths::safe_current_working_directory("/")
}

/// `path.resolve(p)`.
pub fn resolve(p: &str) -> String {
    path::resolve(&[p], cwd)
}

/// `path.relative(from, to)`.
pub fn relative(from: &str, to: &str) -> String {
    let (from, to) = (resolve(from), resolve(to));
    let split = |p: &str| -> Vec<String> {
        p.split('/')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let (from, to) = (split(&from), split(&to));
    let shared = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut out: Vec<&str> = from.iter().skip(shared).map(|_| "..").collect();
    out.extend(to.iter().skip(shared).map(String::as_str));
    out.join("/")
}

/// The test every containment check makes of a relative path: does it leave?
pub(crate) fn leaves(relative: &str) -> bool {
    relative.starts_with("..") || path::is_absolute(relative)
}

/// `existsSync(p)`: links followed.
pub fn exists(p: &str) -> bool {
    Path::new(p).exists()
}

pub(crate) fn stat(p: &str) -> Result<Metadata, Error> {
    fs::metadata(p).map_err(|e| on_path(&e, "stat", p))
}

pub(crate) fn is_file(p: &str) -> bool {
    fs::metadata(p).is_ok_and(|m| m.is_file())
}

/// `lstatSync(p, { throwIfNoEntry: false })`: only a missing entry is no error.
pub(crate) fn lstat(p: &str) -> Result<Option<Metadata>, Error> {
    match fs::symlink_metadata(p) {
        Ok(found) => Ok(Some(found)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(on_path(&e, "lstat", p)),
    }
}

/// The names in a directory, in the byte order libuv hands them over.
pub(crate) fn read_dir(p: &str) -> Result<Vec<(String, fs::FileType)>, Error> {
    let fail = |e: io::Error| on_path(&e, "scandir", p);
    let mut entries = Vec::new();
    for entry in fs::read_dir(p).map_err(fail)? {
        let entry = entry.map_err(fail)?;
        entries.push((entry.file_name(), entry.file_type().map_err(fail)?));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(entries
        .into_iter()
        .map(|(name, kind)| (name.to_string_lossy().into_owned(), kind))
        .collect())
}

pub(crate) fn realpath(p: &str) -> Result<String, Error> {
    fs::canonicalize(p)
        .map(|real| real.to_string_lossy().into_owned())
        .map_err(|e| on_path(&e, "realpath", p))
}

/// `mkdirSync(dir, { recursive: true, mode })`: the mode is of every directory it makes.
pub(crate) fn make_dirs_with_mode(dir: &str, mode: u32) -> Result<(), Error> {
    sb_log::node_fs::make_dirs_with_mode(Path::new(dir), mode)
        .map_err(|e| on_path(&e, "mkdir", dir))
}

pub(crate) fn chmod(p: &str, mode: u32) -> Result<(), Error> {
    fs::set_permissions(p, Permissions::from_mode(mode)).map_err(|e| on_path(&e, "chmod", p))
}

/// `copyFileSync` as libuv does it: a new file takes the source's mode, a file that is the
/// source is left alone, and a destination half written is removed.
pub(crate) fn copy_file(from: &str, to: &str) -> Result<(), Error> {
    let fail = |e: io::Error| on_two(&e, "copyfile", from, to);
    let mut source = File::open(from).map_err(fail)?;
    let found = source.metadata().map_err(fail)?;
    let mut destination = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(found.mode())
        .open(to)
        .map_err(fail)?;
    let there = destination.metadata().map_err(fail)?;
    if (there.dev(), there.ino()) == (found.dev(), found.ino()) {
        return Ok(());
    }
    let copied = destination
        .set_len(0)
        .and_then(|()| destination.set_permissions(found.permissions()))
        .and_then(|()| io::copy(&mut source, &mut destination));
    copied.map(drop).map_err(|e| {
        let _ = fs::remove_file(to);
        fail(e)
    })
}

pub(crate) fn rename(from: &str, to: &str) -> Result<(), Error> {
    fs::rename(from, to).map_err(|e| on_two(&e, "rename", from, to))
}

pub(crate) fn symlink(target: &str, link: &str) -> Result<(), Error> {
    std::os::unix::fs::symlink(target, link).map_err(|e| on_two(&e, "symlink", target, link))
}

/// `rmSync(p, { force: true })`.
pub(crate) fn remove(p: &str) -> Result<(), Error> {
    let gone = |e: &io::Error| e.kind() == io::ErrorKind::NotFound;
    match fs::symlink_metadata(p) {
        Err(e) if gone(&e) => return Ok(()),
        Err(e) => return Err(on_path(&e, "lstat", p)),
        Ok(found) if found.is_dir() => {
            return Err(Error::System {
                code: "ERR_FS_EISDIR".to_owned(),
                message: format!("Path is a directory: rm returned EISDIR (is a directory) {p}"),
            });
        }
        Ok(_) => {}
    }
    match fs::remove_file(p) {
        Err(e) if !gone(&e) => Err(on_path(&e, "unlink", p)),
        _ => Ok(()),
    }
}

pub(crate) fn write(p: &str, content: &str) -> Result<(), Error> {
    let mut file = File::create(p).map_err(|e| on_path(&e, "open", p))?;
    file.write_all(content.as_bytes())
        .map_err(|e| Error::system(&e, "write"))
}

/// `readFileSync(p)`.
pub(crate) fn read(p: &str) -> Result<Vec<u8>, Error> {
    let mut file = File::open(p).map_err(|e| on_path(&e, "open", p))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|e| Error::system(&e, "read"))?;
    Ok(bytes)
}

/// `fileSha256(file)`, read in chunks.
pub fn file_sha256(file: &str) -> Result<String, Error> {
    let mut opened = File::open(file).map_err(|e| on_path(&e, "open", file))?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        let read = opened
            .read(&mut buffer)
            .map_err(|e| Error::system(&e, "read"))?;
        if read == 0 {
            break;
        }
        hash.update(buffer.get(..read).unwrap_or_default());
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// `randomBytes(bytes).toString("hex")`, for names that only have to differ.
pub(crate) fn random_hex(bytes: usize) -> String {
    let seed = RandomState::new();
    (0..bytes)
        .map(|i| format!("{:02x}", seed.hash_one(i) as u8))
        .collect()
}

/// The real path of `target`, resolved as far as it exists.
pub fn real_path_as_far_as_it_exists(target: &str) -> String {
    let mut current = resolve(target);
    let mut tail: Vec<String> = Vec::new();
    loop {
        if let Ok(real) = realpath(&current) {
            let mut parts = vec![real.as_str()];
            parts.extend(tail.iter().rev().map(String::as_str));
            return path::join(&parts);
        }
        let parent = path::dirname(&current);
        if parent == current {
            return resolve(target);
        }
        tail.push(path::basename(&current).to_owned());
        current = parent;
    }
}

/// A place inside a root, checked on disk. Only [`resolve_inside_root`] makes one.
#[derive(Clone, Debug)]
pub struct InsideRoot {
    target: String,
    canonical: String,
}

impl InsideRoot {
    /// The path as the operator named it.
    pub fn target(&self) -> &str {
        &self.target
    }

    /// The same place with every link above it resolved.
    pub fn canonical(&self) -> &str {
        &self.canonical
    }
}

/// `relative` inside `root`, or why it does not belong to it. `walked` are the real
/// directories the backup itself reaches through a link.
pub fn resolve_inside_root(
    root: &str,
    member: &str,
    walked: &[String],
) -> Result<InsideRoot, String> {
    let lexical = path::resolve(&[root, member], cwd);
    let lexical_relative = relative(root, &lexical);
    if lexical_relative.is_empty() || leaves(&lexical_relative) {
        return Err(format!("resolves to {lexical}, outside the root {root}"));
    }
    let real_root = real_path_as_far_as_it_exists(root);
    let real_dir = real_path_as_far_as_it_exists(&path::dirname(&lexical));
    let inside = |container: &str| !leaves(&relative(container, &real_dir));
    let canonical = path::join(&[&real_dir, path::basename(&lexical)]);
    if !inside(&real_root) && !walked.iter().any(|w| inside(w)) {
        return Err(format!(
            "resolves to {canonical}, outside the root {real_root} (reached through a symlink \
             the backup does not walk)"
        ));
    }
    Ok(InsideRoot {
        target: lexical,
        canonical,
    })
}

/// Measured with a probe file, once per directory. A directory that cannot be probed answers
/// yes; removing the probe can still fail, and that fails the restore.
pub(crate) fn directory_is_case_insensitive(dir: &str) -> Result<bool, Error> {
    static KNOWN: Mutex<Option<HashMap<String, bool>>> = Mutex::new(None);
    let existing = real_path_as_far_as_it_exists(dir);
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let known = known.get_or_insert_default();
    if let Some(answer) = known.get(&existing) {
        return Ok(*answer);
    }
    let token = format!("strada-case-probe-{}", random_hex(6));
    let probe = path::join(&[&existing, &format!(".{token}")]);
    let written = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&probe);
    let answer = match written {
        Ok(_) => exists(&path::join(&[
            &existing,
            &format!(".{}", token.to_uppercase()),
        ])),
        Err(_) => true,
    };
    remove(&probe)?;
    known.insert(existing, answer);
    Ok(answer)
}
