//! `installNetworkGuard` of `scripts/ci/live-verify-weights.mjs`, for a native process: every
//! socket, connection, name lookup and new process is refused. There is no way back. On Linux
//! and macOS the system itself refuses the calling thread; Windows has no such filter, so there,
//! as in the original, the process replaces the functions it would call, for all its threads.

use std::io;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Linux: a seccomp filter hands each of the calls to a thread the filter does not bind, which
/// writes it down and refuses it. (A signal could not: glibc blocks every one around a spawn.)
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod system {
    #![allow(unsafe_code)]

    use std::io;
    use std::sync::mpsc;
    use std::sync::{Mutex, PoisonError};

    static CALLS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

    fn refused() -> Vec<(libc::c_long, &'static str)> {
        let mut calls = vec![
            (libc::SYS_socket, "socket"),
            (libc::SYS_connect, "connect"),
            (libc::SYS_execve, "execve"),
            (libc::SYS_execveat, "execveat"),
            (libc::SYS_clone, "clone"),
            (libc::SYS_clone3, "clone3"),
        ];
        #[cfg(target_arch = "x86_64")]
        calls.extend([(libc::SYS_fork, "fork"), (libc::SYS_vfork, "vfork")]);
        calls
    }

    fn calls() -> std::sync::MutexGuard<'static, Vec<&'static str>> {
        CALLS.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Answers every call the filter of `listener` holds back with `EPERM`.
    fn supervise(listener: libc::c_int) {
        let names = refused();
        loop {
            // SAFETY: all zeroes is a `seccomp_notif`, as the kernel asks of the one passed.
            let mut asked: libc::seccomp_notif = unsafe { std::mem::zeroed() };
            // SAFETY: the request names the type of `asked`, which lives through the call.
            if unsafe { libc::ioctl(listener, libc::SECCOMP_IOCTL_NOTIF_RECV, &raw mut asked) } != 0
            {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return;
            }
            let number = libc::c_long::from(asked.data.nr);
            calls().push(
                names
                    .iter()
                    .find(|(n, _)| *n == number)
                    .map_or("system call", |(_, name)| name),
            );
            let mut answer = libc::seccomp_notif_resp {
                id: asked.id,
                val: 0,
                error: -libc::EPERM,
                flags: 0,
            };
            // SAFETY: the request names the type of `answer`, which lives through the call.
            unsafe { libc::ioctl(listener, libc::SECCOMP_IOCTL_NOTIF_SEND, &raw mut answer) };
        }
    }

    pub(super) fn install() -> io::Result<()> {
        let statement = |code: u32, jt: u8, jf: u8, k: u32| libc::sock_filter {
            code: code as u16,
            jt,
            jf,
            k,
        };
        // The number of the call is the first word of `seccomp_data`.
        let mut filter = vec![statement(
            libc::BPF_LD | libc::BPF_W | libc::BPF_ABS,
            0,
            0,
            0,
        )];
        for (number, _) in refused() {
            filter.push(statement(
                libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K,
                0,
                1,
                number as u32,
            ));
            filter.push(statement(
                libc::BPF_RET | libc::BPF_K,
                0,
                0,
                libc::SECCOMP_RET_USER_NOTIF,
            ));
        }
        filter.push(statement(
            libc::BPF_RET | libc::BPF_K,
            0,
            0,
            libc::SECCOMP_RET_ALLOW,
        ));
        let program = libc::sock_fprog {
            len: filter.len() as u16,
            filter: filter.as_mut_ptr(),
        };
        // The supervisor starts before the filter, which would hold back its start.
        let (give, listener) = mpsc::channel();
        std::thread::Builder::new()
            .name("network-guard".to_owned())
            .spawn(move || {
                if let Ok(listener) = listener.recv() {
                    supervise(listener);
                }
            })?;
        // SAFETY: `program` points at `filter`, which lives through the call that copies it.
        let made = unsafe {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(io::Error::last_os_error());
            }
            libc::syscall(
                libc::SYS_seccomp,
                libc::SECCOMP_SET_MODE_FILTER,
                libc::SECCOMP_FILTER_FLAG_NEW_LISTENER,
                &raw const program,
            )
        };
        let made = libc::c_int::try_from(made).unwrap_or(-1);
        if made < 0 {
            return Err(io::Error::last_os_error());
        }
        give.send(made).map_err(io::Error::other)
    }

    pub(super) fn attempts() -> Vec<String> {
        calls().iter().map(|name| (*name).to_owned()).collect()
    }

    pub(super) fn clear() {
        calls().clear();
    }

    /// The guard itself refused the probe: it saw the call and the probe failed.
    pub(super) fn blocked(probe: impl FnOnce() -> io::Result<()>) -> bool {
        let before = calls().len();
        probe().is_err() && calls().len() > before
    }
}

/// macOS: the sandbox denies the calls. It tells nothing of what it refused.
#[cfg(target_os = "macos")]
mod system {
    #![allow(unsafe_code)]

    use std::ffi::{c_char, c_int};
    use std::io;

    unsafe extern "C" {
        fn sandbox_init(profile: *const c_char, flags: u64, error: *mut *mut c_char) -> c_int;
    }

    pub(super) fn install() -> io::Result<()> {
        let profile =
            c"(version 1)(allow default)(deny network*)(deny process-fork)(deny process-exec*)";
        let mut error = std::ptr::null_mut();
        // SAFETY: the profile is a C string, and `error` takes the message of a refusal.
        if unsafe { sandbox_init(profile.as_ptr(), 0, &raw mut error) } != 0 {
            return Err(io::Error::other("sandbox_init failed"));
        }
        Ok(())
    }

    pub(super) fn attempts() -> Vec<String> {
        Vec::new()
    }

    pub(super) fn clear() {}

    pub(super) fn blocked(probe: impl FnOnce() -> io::Result<()>) -> bool {
        probe().is_err()
    }
}

/// Windows: the entries of the executable's import address table that would open a socket,
/// connect, look a name up or start a process are pointed at functions that write the call down
/// and fail. An entry is known by the address it holds, however the linker named the import.
#[cfg(windows)]
mod system {
    #![allow(unsafe_code)]

    use std::ffi::c_void;
    use std::io;
    use std::sync::{Mutex, PoisonError};

    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, SetLastError};
    use windows_sys::Win32::Networking::WinSock::{INVALID_SOCKET, WSAEACCES, WSASetLastError};
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};

    static CALLS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

    fn calls() -> std::sync::MutexGuard<'static, Vec<&'static str>> {
        CALLS.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn deny(name: &'static str) {
        calls().push(name);
        // SAFETY: both only set the calling thread's last error.
        unsafe {
            SetLastError(ERROR_ACCESS_DENIED);
            WSASetLastError(WSAEACCES);
        }
    }

    unsafe extern "system" fn socket(_: i32, _: i32, _: i32) -> usize {
        deny("socket");
        INVALID_SOCKET
    }

    unsafe extern "system" fn wsa_socket(
        _: i32,
        _: i32,
        _: i32,
        _: *const c_void,
        _: u32,
        _: u32,
    ) -> usize {
        deny("socket");
        INVALID_SOCKET
    }

    unsafe extern "system" fn connect(_: usize, _: *const c_void, _: i32) -> i32 {
        deny("connect");
        -1
    }

    unsafe extern "system" fn getaddrinfo(
        _: *const u8,
        _: *const u8,
        _: *const c_void,
        _: *mut *mut c_void,
    ) -> i32 {
        deny("getaddrinfo");
        WSAEACCES
    }

    unsafe extern "system" fn gethostbyaddr(_: *const u8, _: i32, _: i32) -> *mut c_void {
        deny("gethostbyaddr");
        std::ptr::null_mut()
    }

    #[allow(clippy::too_many_arguments)]
    unsafe extern "system" fn create_process(
        _: *const u16,
        _: *mut u16,
        _: *const c_void,
        _: *const c_void,
        _: i32,
        _: u32,
        _: *const c_void,
        _: *const u16,
        _: *const c_void,
        _: *mut c_void,
    ) -> i32 {
        deny("CreateProcessW");
        0
    }

    /// The addresses `name` of the loaded `library` goes by.
    fn address(library: &str, name: &std::ffi::CStr) -> Option<usize> {
        let wide: Vec<u16> = library.encode_utf16().chain([0]).collect();
        // SAFETY: `wide` and `name` are terminated strings that live through the calls.
        unsafe {
            let module = GetModuleHandleW(wide.as_ptr());
            if module.is_null() {
                return None;
            }
            GetProcAddress(module, name.as_ptr().cast()).map(|f| f as usize)
        }
    }

    /// The slots of the executable's import address table: directory 12 of its headers.
    fn import_table() -> io::Result<(*mut usize, usize)> {
        // SAFETY: a null name asks for the executable, whose headers are mapped at its base and
        // laid out as read here (PE: `e_lfanew` at 0x3c, the optional header 24 bytes on).
        unsafe {
            let base = GetModuleHandleW(std::ptr::null()).cast::<u8>();
            if base.is_null() {
                return Err(io::Error::last_os_error());
            }
            let read = |at: usize| base.add(at).cast::<u32>().read_unaligned() as usize;
            let directories = read(0x3c)
                + 24
                + if cfg!(target_pointer_width = "64") {
                    112
                } else {
                    96
                };
            let (at, size) = (read(directories + 12 * 8), read(directories + 12 * 8 + 4));
            if at == 0 {
                return Err(io::Error::other("no import address table"));
            }
            Ok((base.add(at).cast::<usize>(), size / size_of::<usize>()))
        }
    }

    pub(super) fn install() -> io::Result<()> {
        let mut hooks: Vec<(usize, usize)> = Vec::new();
        let mut hook = |libraries: &[&str], name: &std::ffi::CStr, instead: *const ()| {
            for library in libraries {
                if let Some(real) = address(library, name) {
                    hooks.push((real, instead as usize));
                }
            }
        };
        let winsock: &[&str] = &["ws2_32.dll"];
        hook(winsock, c"socket", socket as *const ());
        hook(winsock, c"WSASocketW", wsa_socket as *const ());
        hook(winsock, c"connect", connect as *const ());
        hook(winsock, c"getaddrinfo", getaddrinfo as *const ());
        hook(winsock, c"gethostbyaddr", gethostbyaddr as *const ());
        hook(
            &["kernel32.dll", "kernelbase.dll"],
            c"CreateProcessW",
            create_process as *const (),
        );
        let (table, slots) = import_table()?;
        let bytes = slots * size_of::<usize>();
        let mut before = 0;
        // SAFETY: the range is the table the headers name, mapped as long as the process.
        if unsafe { VirtualProtect(table.cast(), bytes, PAGE_READWRITE, &raw mut before) } == 0 {
            return Err(io::Error::last_os_error());
        }
        for slot in 0..slots {
            // SAFETY: `slot` is inside the table, just made writable. A replacement has the
            // signature of the function it stands for.
            unsafe {
                let entry = table.add(slot);
                if let Some((_, instead)) = hooks.iter().find(|(real, _)| *real == entry.read()) {
                    entry.write_volatile(*instead);
                }
            }
        }
        // SAFETY: the same range, given the protection it had.
        unsafe { VirtualProtect(table.cast(), bytes, before, &raw mut before) };
        Ok(())
    }

    pub(super) fn attempts() -> Vec<String> {
        calls().iter().map(|name| (*name).to_owned()).collect()
    }

    pub(super) fn clear() {
        calls().clear();
    }

    /// The guard itself refused the probe: it saw the call and the probe failed.
    pub(super) fn blocked(probe: impl FnOnce() -> io::Result<()>) -> bool {
        let before = calls().len();
        probe().is_err() && calls().len() > before
    }
}

/// Elsewhere there is no guard, and the self-test says so.
#[cfg(not(any(
    windows,
    target_os = "macos",
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
)))]
mod system {
    use std::io;

    pub(super) fn install() -> io::Result<()> {
        Err(io::Error::other("no network guard on this system"))
    }

    pub(super) fn attempts() -> Vec<String> {
        Vec::new()
    }

    pub(super) fn clear() {}

    pub(super) fn blocked(_: impl FnOnce() -> io::Result<()>) -> bool {
        false
    }
}

/// The calls refused so far, in order.
#[must_use]
pub fn attempts() -> Vec<String> {
    system::attempts()
}

/// Refuses this thread (on Windows, this process) the network and new processes from here on. When the system cannot,
/// [`self_test`] finds every probe let through.
pub fn install() {
    // The self-test is what tells whether the guard holds.
    let _ = system::install();
}

/// Each probe must be refused by the guard itself, not by a closed port. Loopback only, but for
/// the name looked up. The probes' own attempts are not counted afterwards.
#[must_use]
pub fn self_test() -> [(&'static str, bool); 5] {
    let local = SocketAddr::from(([127, 0, 0, 1], 9));
    let lookup = if cfg!(target_os = "macos") {
        "example.com:9"
    } else {
        "strada-live-verify.invalid:9"
    };
    let results = [
        (
            "fetch",
            system::blocked(|| TcpStream::connect(local).map(drop)),
        ),
        (
            "net.Socket.connect",
            system::blocked(|| {
                TcpStream::connect_timeout(&local, Duration::from_secs(1)).map(drop)
            }),
        ),
        (
            "https.get",
            system::blocked(|| UdpSocket::bind("127.0.0.1:0").map(drop)),
        ),
        (
            "dns.lookup",
            system::blocked(|| lookup.to_socket_addrs().map(drop)),
        ),
        (
            "child_process.spawn (ESM import)",
            system::blocked(spawn_probe),
        ),
    ];
    system::clear();
    results
}

fn spawn_probe() -> io::Result<()> {
    let mut child = Command::new(std::env::current_exe()?)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    // It started: the guard did not hold.
    let _ = child.kill();
    let _ = child.wait();
    Ok(())
}
