//! What `node:fs` gives of the system itself, where Windows differs from Unix: real paths, the
//! identity and mode of a file, links, `rename` and `unlink`. On Unix these are the system's own
//! calls; on Windows they are libuv's (`deps/uv/src/win/fs.c`).

use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

pub use sb_js::path::named;

/// `fs.realpathSync.native(p)`, which `fs/promises` `realpath` is too.
///
/// # Errors
///
/// What the system refused.
pub fn canonicalize(p: impl AsRef<Path>) -> io::Result<PathBuf> {
    let real = fs::canonicalize(named(&p))?;
    #[cfg(windows)]
    let real = plain(real);
    Ok(real)
}

/// The path without `\\?\`, as libuv hands it over.
#[cfg(windows)]
pub(crate) fn plain(real: PathBuf) -> PathBuf {
    let text = real.to_string_lossy();
    if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{share}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        real.clone()
    }
}

/// `fs.realpathSync(p)`. On Windows Node walks the path itself and follows links only: a short
/// name (`RUNNER~1`) and the case stay as given.
///
/// # Errors
///
/// What the system refused.
#[cfg(not(windows))]
pub fn realpath_js(p: &str) -> io::Result<String> {
    Ok(fs::canonicalize(p)?.to_string_lossy().into_owned())
}

/// `fs.realpathSync(p)`. On Windows Node walks the path itself and follows links only: a short
/// name (`RUNNER~1`) and the case stay as given.
///
/// # Errors
///
/// What the system refused.
#[cfg(windows)]
// The lengths here are byte indexes into the path.
#[allow(clippy::disallowed_methods)]
pub fn realpath_js(p: &str) -> io::Result<String> {
    use sb_js::path::win32;

    let cwd = || {
        std::env::current_dir()
            .map(|d| d.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let mut path = win32::resolve(&[p], cwd);
    let mut links = 0;
    'walk: loop {
        let mut at = root_length(&path);
        fs::symlink_metadata(named(path.get(..at).unwrap_or_default()))?;
        while at < path.len() {
            let rest = path.get(at..).unwrap_or_default();
            let end = rest.find(['\\', '/']).map_or(path.len(), |i| at + i);
            let base = path.get(..end).unwrap_or_default().to_owned();
            if fs::symlink_metadata(named(&base))?.is_symlink() {
                links += 1;
                if links > 32 {
                    return Err(super::node_fs::node_error("ELOOP"));
                }
                let target = fs::read_link(named(&base))?;
                let target = plain(target).to_string_lossy().into_owned();
                let previous = win32::dirname(&base);
                let resolved = win32::resolve(&[&previous, &target], cwd);
                let remainder = path.get(end..).unwrap_or_default();
                let remainder = remainder.trim_start_matches(['\\', '/']);
                path = win32::resolve(&[&resolved, remainder], cwd);
                continue 'walk;
            }
            at = end + 1;
        }
        return Ok(path);
    }
}

/// The length of `splitRoot`'s match: a drive or a share and the separators after it.
#[cfg(windows)]
fn root_length(path: &str) -> usize {
    let bytes = path.as_bytes();
    let separator = |b: &u8| *b == b'\\' || *b == b'/';
    let skip = |from: usize, separators: bool| {
        from + bytes
            .get(from..)
            .unwrap_or_default()
            .iter()
            .take_while(|b| separator(b) == separators)
            .count()
    };
    let end = if matches!(bytes, [letter, b':', ..] if letter.is_ascii_alphabetic()) {
        2
    } else if bytes.len() > 2 && bytes.get(..2).is_some_and(|b| b.iter().all(separator)) {
        let server = skip(2, false);
        let share = skip(server, true);
        let done = skip(share, false);
        if server > 2 && share > server && done > share {
            done
        } else {
            0
        }
    } else {
        0
    };
    skip(end, true)
}

/// `stat.dev` and `stat.ino` of the entry `found` was read from at `path`; a link itself when
/// `found` is one (`lstat`).
///
/// # Errors
///
/// On Windows, where the numbers are asked of the file: what the system refused.
#[cfg(unix)]
pub fn identity(found: &Metadata, _path: impl AsRef<Path>) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    Ok((found.dev(), found.ino()))
}

/// `stat.dev` and `stat.ino` of the entry `found` was read from at `path`; a link itself when
/// `found` is one (`lstat`).
///
/// # Errors
///
/// On Windows, where the numbers are asked of the file: what the system refused.
#[cfg(windows)]
pub fn identity(found: &Metadata, path: impl AsRef<Path>) -> io::Result<(u64, u64)> {
    let information = information_at(path.as_ref(), found.is_symlink())?;
    Ok(identity_of(&information))
}

/// `stat.dev` and `stat.ino` of an open file (`fstat`).
///
/// # Errors
///
/// What the system refused.
#[cfg(unix)]
pub fn file_identity(file: &File) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let found = file.metadata()?;
    Ok((found.dev(), found.ino()))
}

/// `stat.dev` and `stat.ino` of an open file (`fstat`).
///
/// # Errors
///
/// What the system refused.
#[cfg(windows)]
pub fn file_identity(file: &File) -> io::Result<(u64, u64)> {
    Ok(identity_of(&information(file)?))
}

/// `stat.nlink`.
///
/// # Errors
///
/// On Windows, where it is asked of the file: what the system refused.
#[cfg(unix)]
pub fn links(found: &Metadata, _path: impl AsRef<Path>) -> io::Result<u64> {
    use std::os::unix::fs::MetadataExt;
    Ok(found.nlink())
}

/// `stat.nlink`.
///
/// # Errors
///
/// On Windows, where it is asked of the file: what the system refused.
#[cfg(windows)]
pub fn links(found: &Metadata, path: impl AsRef<Path>) -> io::Result<u64> {
    let information = information_at(path.as_ref(), found.is_symlink())?;
    Ok(u64::from(information.nNumberOfLinks))
}

#[cfg(windows)]
type Information = windows_sys::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION;

#[cfg(windows)]
fn identity_of(information: &Information) -> (u64, u64) {
    (
        u64::from(information.dwVolumeSerialNumber),
        u64::from(information.nFileIndexHigh) << 32 | u64::from(information.nFileIndexLow),
    )
}

#[cfg(windows)]
fn information_at(path: &Path, link: bool) -> io::Result<Information> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    };

    let mut flags = FILE_FLAG_BACKUP_SEMANTICS;
    if link {
        flags |= FILE_FLAG_OPEN_REPARSE_POINT;
    }
    let file = OpenOptions::new()
        .access_mode(0)
        .custom_flags(flags)
        .open(named(&path))?;
    information(&file)
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn information(file: &File) -> io::Result<Information> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::GetFileInformationByHandle;

    // SAFETY: the structure is plain numbers, and the handle is open for the call.
    let mut information: Information = unsafe { std::mem::zeroed() };
    let done = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) };
    if done == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(information)
}

/// `stat.mtimeNs` and `stat.ctimeNs` of the entry `found` was read from at `path`. On Windows
/// the second is the change time of the volume, which `std` does not give.
///
/// # Errors
///
/// On Windows, where it is asked of the file: what the system refused.
#[cfg(unix)]
pub fn times_ns(found: &Metadata, _path: impl AsRef<Path>) -> io::Result<(i128, i128)> {
    use std::os::unix::fs::MetadataExt;
    let ns = |seconds: i64, nanos: i64| i128::from(seconds) * 1_000_000_000 + i128::from(nanos);
    Ok((
        ns(found.mtime(), found.mtime_nsec()),
        ns(found.ctime(), found.ctime_nsec()),
    ))
}

/// `stat.mtimeNs` and `stat.ctimeNs` of the entry `found` was read from at `path`. On Windows
/// the second is the change time of the volume, which `std` does not give.
///
/// # Errors
///
/// On Windows, where it is asked of the file: what the system refused.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn times_ns(found: &Metadata, path: impl AsRef<Path>) -> io::Result<(i128, i128)> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_BASIC_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FileBasicInfo,
        GetFileInformationByHandleEx,
    };

    let mut flags = FILE_FLAG_BACKUP_SEMANTICS;
    if found.is_symlink() {
        flags |= FILE_FLAG_OPEN_REPARSE_POINT;
    }
    let file = OpenOptions::new()
        .access_mode(0)
        .custom_flags(flags)
        .open(named(&path))?;
    // SAFETY: the structure is plain numbers, its size is given, and the handle is open.
    let mut basic: FILE_BASIC_INFO = unsafe { std::mem::zeroed() };
    let done = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileBasicInfo,
            (&raw mut basic).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    };
    if done == 0 {
        return Err(io::Error::last_os_error());
    }
    // 100 ns since 1601, taken to the Unix epoch.
    let ns = |ticks: i64| (i128::from(ticks) - 116_444_736_000_000_000) * 100;
    Ok((ns(basic.LastWriteTime), ns(basic.ChangeTime)))
}

/// `stat.mtime` as whole seconds and nanoseconds since 1970.
pub fn mtime(found: &Metadata) -> (i64, i64) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (found.mtime(), found.mtime_nsec())
    }
    #[cfg(not(unix))]
    since_1970(found.modified())
}

/// `stat.atime` as whole seconds and nanoseconds since 1970.
pub fn atime(found: &Metadata) -> (i64, i64) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (found.atime(), found.atime_nsec())
    }
    #[cfg(not(unix))]
    since_1970(found.accessed())
}

#[cfg(not(unix))]
fn since_1970(time: io::Result<std::time::SystemTime>) -> (i64, i64) {
    let Ok(time) = time else {
        return (0, 0);
    };
    let (seconds, nanos) = match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(after) => (after.as_secs() as i64, i64::from(after.subsec_nanos())),
        Err(before) => {
            let before = before.duration();
            (
                -(before.as_secs() as i64),
                -i64::from(before.subsec_nanos()),
            )
        }
    };
    if nanos < 0 {
        (seconds - 1, nanos + 1_000_000_000)
    } else {
        (seconds, nanos)
    }
}

/// `stat.mode`. Windows has the read-only attribute alone.
#[cfg(unix)]
pub fn mode_of(found: &Metadata) -> u32 {
    use std::os::unix::fs::MetadataExt;
    found.mode()
}

/// `stat.mode`. Windows has the read-only attribute alone.
#[cfg(not(unix))]
pub fn mode_of(found: &Metadata) -> u32 {
    let kind = if found.is_symlink() {
        0o120_000
    } else if found.is_dir() {
        0o040_000
    } else {
        0o100_000
    };
    kind | if found.permissions().readonly() {
        0o444
    } else {
        0o666
    }
}

/// `chmodSync(p, mode)`. On Windows only the owner's write bit counts: it sets or takes the
/// read-only attribute.
///
/// # Errors
///
/// What the system refused.
#[cfg(unix)]
pub fn set_mode(p: impl AsRef<Path>, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(p, fs::Permissions::from_mode(mode))
}

/// `chmodSync(p, mode)`. On Windows only the owner's write bit counts: it sets or takes the
/// read-only attribute.
///
/// # Errors
///
/// What the system refused.
#[cfg(not(unix))]
pub fn set_mode(p: impl AsRef<Path>, mode: u32) -> io::Result<()> {
    let p = &named(&p);
    // Of a link it is the link's own.
    let mut permissions = fs::symlink_metadata(p)?.permissions();
    permissions.set_readonly(mode & 0o200 == 0);
    fs::set_permissions(p, permissions)
}

/// The `mode` of `open`, for a file the call creates.
pub fn create_mode(options: &mut OpenOptions, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(mode);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_READONLY;
        if mode & 0o200 == 0 {
            options.attributes(FILE_ATTRIBUTE_READONLY);
        }
    }
}

/// `symlinkSync(target, link)`, with no type given: on Windows a link to a directory when the
/// target is one.
///
/// # Errors
///
/// What the system refused.
pub fn symlink(target: &str, link: &str) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(windows)]
    {
        let named = sb_js::path::win32::resolve(&[link, "..", target], || {
            std::env::current_dir()
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
        let target = match sb_js::path::win32::is_absolute(target) {
            true => self::named(target),
            false => PathBuf::from(target.replace('/', "\\")),
        };
        let link = self::named(link);
        if fs::metadata(self::named(&named)).is_ok_and(|m| m.is_dir()) {
            std::os::windows::fs::symlink_dir(target, link)
        } else {
            std::os::windows::fs::symlink_file(target, link)
        }
    }
}

/// `openSync(p, "w")`. Of a directory Node says `EISDIR` on every system: libuv reads Windows'
/// own refusal so.
///
/// # Errors
///
/// What the system refused.
pub fn create(p: impl AsRef<Path>) -> io::Result<File> {
    let p = &named(&p);
    let made = File::create(p);
    #[cfg(windows)]
    let made = made.map_err(|refused| {
        if fs::metadata(p).is_ok_and(|found| found.is_dir()) {
            super::node_fs::node_error("EISDIR")
        } else {
            refused
        }
    });
    made
}

/// `renameSync(from, to)`: `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING` on Windows, which
/// refuses a target that is read-only or held open (`EPERM`, `EBUSY`).
///
/// # Errors
///
/// What the system refused.
#[cfg(not(windows))]
pub fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
    fs::rename(from, to)
}

/// `renameSync(from, to)`: `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING` on Windows, which
/// refuses a target that is read-only or held open (`EPERM`, `EBUSY`).
///
/// # Errors
///
/// What the system refused.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MoveFileExW};

    let (from, to) = (wide(from.as_ref())?, wide(to.as_ref())?);
    // SAFETY: both texts end in a NUL and live for the call.
    let done = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_REPLACE_EXISTING) };
    if done == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// `path.toNamespacedPath(p)` in UTF-16 with a NUL behind it.
#[cfg(windows)]
fn wide(p: &Path) -> io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;

    let mut wide: Vec<u16> = named(p).as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return Err(super::node_fs::node_error("EINVAL"));
    }
    wide.push(0);
    Ok(wide)
}

/// `existsSync(p)`. Links are followed on Windows too: the Node of a real Windows machine says
/// false of a link that leads nowhere (`access` there says otherwise).
pub fn exists(p: impl AsRef<Path>) -> bool {
    fs::metadata(named(&p)).is_ok()
}

/// `fs.access(p)`, which is not `existsSync`: libuv on Windows asks for the attributes of the
/// path itself, so a link that leads nowhere is there.
pub fn access(p: impl AsRef<Path>) -> bool {
    let p = named(&p);
    if cfg!(windows) {
        fs::symlink_metadata(p).is_ok()
    } else {
        fs::metadata(p).is_ok()
    }
}

/// `unlinkSync(p)`. libuv takes a read-only file away, and a link to a directory, both of which
/// Windows' own `DeleteFile` refuses.
///
/// # Errors
///
/// What the system refused.
pub fn remove_file(p: impl AsRef<Path>) -> io::Result<()> {
    let p = &named(&p);
    let removed = fs::remove_file(p);
    #[cfg(windows)]
    let removed = removed.or_else(|refused| {
        use std::os::windows::fs::FileTypeExt;
        let Ok(found) = fs::symlink_metadata(p) else {
            return Err(refused);
        };
        if found.file_type().is_symlink_dir() {
            return fs::remove_dir(p);
        }
        if !found.permissions().readonly() || found.is_dir() {
            return Err(refused);
        }
        let mut writable = found.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        writable.set_readonly(false);
        fs::set_permissions(p, writable)?;
        fs::remove_file(p).inspect_err(|_| {
            let _ = fs::set_permissions(p, found.permissions());
        })
    });
    removed
}
