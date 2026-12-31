//! What Node answers about processes and the machine: `process.kill(pid, 0)` and
//! `os.hostname()`. Lock files shared with the Node original name both.

/// `process.kill(pid, 0)` does not say the process is gone.
#[cfg(unix)]
pub fn process_is_alive(pid: f64) -> bool {
    // Node refuses a pid that is not a 32-bit integer before it asks anybody.
    if pid != f64::from(pid as i32) {
        return false;
    }
    // SAFETY: signal 0 delivers nothing; the call only reports whether it could.
    #[allow(unsafe_code)]
    let sent = unsafe { libc::kill(pid as i32, 0) };
    sent == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// `process.kill(pid, 0)` does not say the process is gone.
#[cfg(windows)]
pub fn process_is_alive(pid: f64) -> bool {
    if pid != f64::from(pid as i32) {
        return false;
    }
    matches!(kill(pid as i32, 0), Ok(()) | Err("EPERM"))
}

/// `uv_kill`: `process.kill(pid, signal)` on Windows, which has no signal handlers. `SIGINT` (2),
/// `SIGQUIT` (3), `SIGKILL` (9) and `SIGTERM` (15) end the process at once with exit code 1, `0`
/// asks whether it is there, and every other signal is `ENOSYS`.
///
/// # Errors
///
/// libuv's name for what was refused.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn kill(pid: i32, signal: i32) -> Result<(), &'static str> {
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, STILL_ACTIVE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetExitCodeProcess, OpenProcess, PROCESS_QUERY_INFORMATION,
        PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
    };

    // SAFETY: the calls take numbers and a handle this function opened and closes.
    unsafe {
        let named = || crate::node_fs::code_of_win32(GetLastError() as i32);
        let process = if pid == 0 {
            GetCurrentProcess()
        } else {
            let access = PROCESS_TERMINATE | PROCESS_QUERY_INFORMATION | PROCESS_SYNCHRONIZE;
            OpenProcess(access, 0, pid as u32)
        };
        if process.is_null() {
            // ERROR_INVALID_PARAMETER: no process has this id.
            return Err(if GetLastError() == 87 {
                "ESRCH"
            } else {
                named()
            });
        }
        let gone = || {
            let mut status = 0;
            GetExitCodeProcess(process, &mut status) != 0 && status != STILL_ACTIVE as u32
        };
        let answer = match signal {
            2 | 3 | 9 | 15 => {
                if TerminateProcess(process, 1) != 0 {
                    Ok(())
                } else {
                    let refused = GetLastError();
                    // ERROR_ACCESS_DENIED for a process that has ended already.
                    if refused == 5 && (gone() || WaitForSingleObject(process, 0) == WAIT_OBJECT_0)
                    {
                        Err("ESRCH")
                    } else {
                        Err(crate::node_fs::code_of_win32(refused as i32))
                    }
                }
            }
            0 => {
                let mut status = 0;
                if GetExitCodeProcess(process, &mut status) == 0 {
                    Err(named())
                } else if status != STILL_ACTIVE as u32 {
                    Err("ESRCH")
                } else {
                    match WaitForSingleObject(process, 0) {
                        WAIT_OBJECT_0 => Err("ESRCH"),
                        WAIT_TIMEOUT => Ok(()),
                        _ => Err(named()),
                    }
                }
            }
            // libuv's `NSIG` is `SIGWINCH + 1`.
            number if (0..=28).contains(&number) => Err("ENOSYS"),
            _ => Err("EINVAL"),
        };
        if pid != 0 {
            CloseHandle(process);
        }
        answer
    }
}

/// `os.tmpdir()` of Node on Windows, `env` asking `process.env`: `TEMP`, `TMP`, else the system
/// folder's, without a trailing backslash unless it names a drive's root.
pub fn windows_tmpdir(env: impl Fn(&str) -> Option<String>) -> String {
    let given = |name| env(name).filter(|value| !value.is_empty());
    let mut path = given("TEMP").or_else(|| given("TMP")).unwrap_or_else(|| {
        let root = given("SystemRoot").or_else(|| env("windir"));
        format!("{}\\temp", root.unwrap_or_else(|| "undefined".to_owned()))
    });
    if let Some(cut) = path.strip_suffix('\\')
        && !cut.is_empty()
        && !cut.ends_with(':')
    {
        path.pop();
    }
    path
}

/// `os.hostname()`.
#[cfg(unix)]
pub fn host_name() -> String {
    let mut buffer = [0_u8; 256];
    // SAFETY: the pointer and the length are those of `buffer`, which outlives the call.
    #[allow(unsafe_code)]
    let failed = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } != 0;
    if failed {
        return String::new();
    }
    let name = buffer.split(|byte| *byte == 0).next().unwrap_or_default();
    String::from_utf8_lossy(name).into_owned()
}

/// `os.hostname()`: the name the network knows, whose case and length `COMPUTERNAME` does not
/// keep.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn host_name() -> String {
    use windows_sys::Win32::Networking::WinSock::{GetHostNameW, WSACleanup, WSADATA, WSAStartup};

    let mut name = [0_u16; 256];
    // SAFETY: the structure is plain numbers the call fills, and the length is the buffer's. The
    // library is let go only where it was taken.
    let failed = unsafe {
        let mut data: WSADATA = std::mem::zeroed();
        if WSAStartup(0x0202, &raw mut data) != 0 {
            return String::new();
        }
        let failed = GetHostNameW(name.as_mut_ptr(), 256) != 0;
        WSACleanup();
        failed
    };
    if failed {
        return String::new();
    }
    let name = name.split(|unit| *unit == 0).next().unwrap_or_default();
    String::from_utf16_lossy(name)
}

#[cfg(test)]
mod tests {
    #[test]
    fn tmpdir_as_node_on_windows() {
        let tmp = |pairs: &[(&str, &str)]| {
            super::windows_tmpdir(|name| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| (*value).to_owned())
            })
        };
        assert_eq!(tmp(&[("TEMP", "C:\\t\\"), ("TMP", "D:\\u")]), "C:\\t");
        assert_eq!(tmp(&[("TEMP", ""), ("TMP", "D:\\")]), "D:\\");
        assert_eq!(tmp(&[("SystemRoot", "C:\\Windows")]), "C:\\Windows\\temp");
        assert_eq!(tmp(&[("windir", "C:\\W")]), "C:\\W\\temp");
    }
}
