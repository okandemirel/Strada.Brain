//! How Node starts a program on Windows, and the link it makes there.

use std::io;
use std::path::Path;
use std::process::Command;

use sb_log::win_program::{is_file, search_path};

use crate::support::{Env, command_in, env_var, node_shell_name};

/// `program` as libuv finds it: in `cwd` where one is given, then in the environment's `PATH`.
/// Rust would go on to search the parent's `PATH` and the system's folders. Without a `cwd` the
/// folder the command stands in is not asked: `node` is the running one in the original.
pub fn command(program: &str, cwd: Option<&Path>, env: &Env) -> Command {
    let path = env_var(env, "PATH").map(|v| v.to_string_lossy().into_owned());
    let here = cwd
        .map(Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default();
    let here = here.to_string_lossy();
    let look_here = cwd.is_some() && looks_in_the_folder();
    match search_path(program, &here, path.as_deref(), look_here, &is_file) {
        Some(found) => Command::new(found),
        // A file that is not there, so that starting it says `ENOENT`.
        None => Command::new(format!(r".\not-on-path\{program}.exe")),
    }
}

/// The full path of the `node` on `PATH`, as the system spells it for the program itself.
pub fn node_path(env: &Env, cwd: &Path) -> Option<String> {
    let path = env_var(env, "PATH").map(|v| v.to_string_lossy().into_owned());
    let cwd = cwd.to_string_lossy();
    let found = search_path("node", &cwd, path.as_deref(), false, &is_file)?;
    Some(sb_js::path::resolve(&[&found], || cwd.to_string()))
}

/// Whether a program named alone is looked for in the working folder first.
#[allow(unsafe_code)]
fn looks_in_the_folder() -> bool {
    // SAFETY: the name is an empty null-terminated string.
    unsafe {
        windows_sys::Win32::System::Environment::NeedCurrentDirectoryForExePathW([0].as_ptr()) != 0
    }
}

/// The line `program args` for the shell `ComSpec` names: `/d /s /c` for a `cmd`, `-c` for another.
pub fn shell(program: &str, args: &[&str], env: &Env, cwd: &Path) -> Command {
    use std::os::windows::process::CommandExt;
    let mut line = program.to_owned();
    for arg in args {
        line.push(' ');
        line.push_str(arg);
    }
    let shell = node_shell_name(program, env);
    let mut command = command_in(&shell, env, cwd);
    let mut cmd = crate::support::re(r"^(?:.*\\)?cmd(?:\.exe)?$", "i");
    if crate::support::matches(&mut cmd, &shell) {
        command.raw_arg(format!("/d /s /c \"{line}\""));
    } else {
        command.args(["-c", &line]);
    }
    command
}

/// `symlinkSync(target, link, "junction")`, as libuv makes one (`fs__create_junction`): it needs no
/// right, which a symbolic link does.
#[allow(unsafe_code)]
pub fn junction(target: &Path, link: &Path) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::FSCTL_SET_REPARSE_POINT;

    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
    let shown = target.to_string_lossy().replace('/', "\\");
    let named: Vec<u16> = format!(r"\??\{shown}").encode_utf16().collect();
    let shown: Vec<u16> = shown.encode_utf16().collect();
    // Lengths and offsets in bytes; each name has a zero behind it.
    let bytes = |units: usize| {
        u16::try_from(units * 2).map_err(|_| sb_log::node_fs::node_error("ENAMETOOLONG"))
    };
    let head = [
        bytes(4 + named.len() + 1 + shown.len() + 1)?,
        0,
        0,
        bytes(named.len())?,
        bytes(named.len() + 1)?,
        bytes(shown.len())?,
    ];
    let data: Vec<u8> = IO_REPARSE_TAG_MOUNT_POINT
        .to_le_bytes()
        .into_iter()
        .chain(
            head.iter()
                .chain(&named)
                .chain(&[0])
                .chain(&shown)
                .chain(&[0])
                .flat_map(|unit| unit.to_le_bytes()),
        )
        .collect();

    let link = sb_js::path::named(link);
    std::fs::create_dir(&link)?;
    let made = std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&link)
        .and_then(|folder| {
            let length = u32::try_from(data.len()).map_err(io::Error::other)?;
            let mut returned = 0;
            // SAFETY: the handle is open for the call, and the buffer is `length` bytes that live
            // through it; no output is asked for.
            let done = unsafe {
                DeviceIoControl(
                    folder.as_raw_handle(),
                    FSCTL_SET_REPARSE_POINT,
                    data.as_ptr().cast(),
                    length,
                    std::ptr::null_mut(),
                    0,
                    &raw mut returned,
                    std::ptr::null_mut(),
                )
            };
            match done {
                0 => Err(io::Error::last_os_error()),
                _ => Ok(()),
            }
        });
    if made.is_err() {
        let _ = std::fs::remove_dir(&link);
    }
    made
}
