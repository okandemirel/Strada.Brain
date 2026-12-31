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

/// No way to ask without a new dependency: a named holder is taken to be running, so its lock
/// is never broken. To solve before a Windows build.
#[cfg(not(unix))]
pub fn process_is_alive(_pid: f64) -> bool {
    true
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

#[cfg(not(unix))]
pub fn host_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_default()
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
