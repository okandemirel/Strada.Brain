//! `installNetworkGuard` of `scripts/ci/live-verify-weights.mjs`, for a native process: the
//! system itself refuses the calling thread every socket, connection and new process. There is
//! no way back.

use std::io;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Linux: a seccomp filter traps the system calls, and each trap is written down and refused.
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod system {
    #![allow(unsafe_code)]

    use std::io;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const KEPT: usize = 64;
    static CALLS: [AtomicUsize; KEPT] = [const { AtomicUsize::new(0) }; KEPT];
    static COUNT: AtomicUsize = AtomicUsize::new(0);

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

    /// Writes down the call and makes it return `EPERM`. Only atomics: this is a signal handler.
    extern "C" fn on_trap(_: libc::c_int, _: *mut libc::siginfo_t, context: *mut libc::c_void) {
        // SAFETY: the kernel passes the handler of an `SA_SIGINFO` signal a `ucontext_t`.
        let context = unsafe { &mut *context.cast::<libc::ucontext_t>() };
        #[cfg(target_arch = "x86_64")]
        let call = {
            let registers = &mut context.uc_mcontext.gregs;
            let rax = libc::REG_RAX as usize;
            let call = registers[rax];
            registers[rax] = -i64::from(libc::EPERM);
            call
        };
        #[cfg(target_arch = "aarch64")]
        let call = {
            let registers = &mut context.uc_mcontext.regs;
            let call = registers[8];
            registers[0] = (-i64::from(libc::EPERM)) as u64;
            call
        };
        let at = COUNT.fetch_add(1, Ordering::SeqCst);
        if let Some(slot) = CALLS.get(at) {
            slot.store(call as usize, Ordering::SeqCst);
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
                libc::SECCOMP_RET_TRAP,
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
        // SAFETY: `action` is a full `sigaction` whose handler has the `SA_SIGINFO` signature,
        // and `program` points at `filter`, which lives through the call that copies it.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_trap as *const () as usize;
            action.sa_flags = libc::SA_SIGINFO;
            libc::sigemptyset(&raw mut action.sa_mask);
            if libc::sigaction(libc::SIGSYS, &raw const action, std::ptr::null_mut()) != 0
                || libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
                || libc::prctl(
                    libc::PR_SET_SECCOMP,
                    libc::SECCOMP_MODE_FILTER,
                    &raw const program,
                ) != 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    pub(super) fn attempts() -> Vec<String> {
        let names = refused();
        CALLS
            .iter()
            .take(COUNT.load(Ordering::SeqCst))
            .map(|slot| {
                let call = slot.load(Ordering::SeqCst);
                names
                    .iter()
                    .find(|(number, _)| *number as usize == call)
                    .map_or("system call", |(_, name)| name)
                    .to_owned()
            })
            .collect()
    }

    pub(super) fn clear() {
        COUNT.store(0, Ordering::SeqCst);
    }

    /// The guard itself refused the probe: it saw the call and the probe failed.
    pub(super) fn blocked(probe: impl FnOnce() -> io::Result<()>) -> bool {
        let before = COUNT.load(Ordering::SeqCst);
        probe().is_err() && COUNT.load(Ordering::SeqCst) > before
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

/// Elsewhere there is no guard, and the self-test says so.
#[cfg(not(any(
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

/// Refuses this thread the network and new processes from here on. When the system cannot,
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
