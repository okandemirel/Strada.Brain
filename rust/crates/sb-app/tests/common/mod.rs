// Helpers of a test file are test code, which may unwrap; the pseudo-terminal calls have no
// safe form in the standard library.
#![allow(clippy::unwrap_used, unsafe_code, dead_code)]

use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::{Mutex, MutexGuard, PoisonError};

use sb_replay::TempDir;

/// Held while descriptors are made and a child is spawned, so that no other child of this
/// test binary inherits a terminal before it is marked close on exec.
pub fn spawning() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Pty {
    pub master: File,
    pub slave: File,
}

/// A pseudo-terminal of `columns`, raw: what is written comes out as it was, until a test asks
/// for the line discipline back.
pub fn pty(columns: u16) -> Pty {
    let (mut master, mut slave) = (-1, -1);
    let mut size = libc::winsize {
        ws_row: 24,
        ws_col: columns,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: openpty fills the two descriptors and reads `size`; the null pointers ask for no
    // name and the default settings.
    let made = unsafe {
        libc::openpty(
            &raw mut master,
            &raw mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw mut size,
        )
    };
    assert_eq!(made, 0, "openpty");
    // SAFETY: both were just opened and belong to nobody else.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    for fd in [&master, &slave] {
        // SAFETY: an open descriptor.
        let marked = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
        assert_eq!(marked, 0, "fcntl");
    }
    Pty {
        master: File::from(master),
        slave: File::from(slave),
    }
}

pub fn make_raw(terminal: &File) {
    // SAFETY: an all zero `termios` is a valid value, which tcgetattr then overwrites; the
    // descriptor is open for all three calls.
    unsafe {
        let mut settings: libc::termios = std::mem::zeroed();
        assert_eq!(libc::tcgetattr(terminal.as_raw_fd(), &raw mut settings), 0);
        libc::cfmakeraw(&raw mut settings);
        let set = libc::tcsetattr(terminal.as_raw_fd(), libc::TCSANOW, &raw const settings);
        assert_eq!(set, 0);
    }
}

/// Everything read until the other end is gone. A terminal ends with `EIO` on Linux.
pub fn read_all(mut from: impl Read) -> Vec<u8> {
    let mut all = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        match from.read(&mut chunk) {
            Ok(0) => return all,
            Ok(n) => all.extend_from_slice(chunk.get(..n).unwrap_or_default()),
            Err(e) if e.raw_os_error() == Some(libc::EIO) => return all,
            Err(e) => panic!("read: {e}"),
        }
    }
}

/// What a program that has no controlling terminal left on it, and a way to end the reading.
///
/// macOS throws away what was not read yet when the last descriptor of the other end closes, so
/// this one keeps a descriptor open, and writes a mark of its own once the program has left.
pub struct Screen {
    reader: std::thread::JoinHandle<Vec<u8>>,
    held: File,
}

const END: &[u8] = b"\0end of the program\0";

impl Screen {
    /// Starts reading at once, so that the program never waits for room.
    pub fn watch(mut master: File, held: File) -> Self {
        let reader = std::thread::spawn(move || {
            let mut all = Vec::new();
            let mut chunk = [0; 4096];
            while !all.ends_with(END) {
                let n = master.read(&mut chunk).unwrap();
                assert!(n > 0, "the terminal closed under the reader");
                all.extend_from_slice(chunk.get(..n).unwrap());
            }
            all.truncate(all.len() - END.len());
            all
        });
        Screen { reader, held }
    }

    /// Everything the program wrote. Call it once the program has been waited for.
    pub fn finish(mut self) -> Vec<u8> {
        self.held.write_all(END).unwrap();
        self.reader.join().unwrap()
    }
}

/// `command.spawn()`, asked again while the system answers that the program is busy
/// (`ETXTBSY`): a child that another thread forked holds the file this process wrote until it
/// has run its own program.
pub fn spawn(command: &mut Command) -> std::io::Result<Child> {
    for _ in 0..100 {
        match command.spawn() {
            Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            spawned => return spawned,
        }
    }
    command.spawn()
}

/// An install of this package in a folder of its own, holding the built binary.
pub struct Install {
    pub dir: TempDir,
}

impl Install {
    pub fn new() -> Self {
        let dir = TempDir::new().unwrap();
        fs::write(dir.join("package.json"), "{\"name\":\"strada-brain\"}").unwrap();
        // Under another name first: nothing looks for it there while it is written.
        fs::copy(env!("CARGO_BIN_EXE_strada"), dir.join("strada-rs.new")).unwrap();
        fs::rename(dir.join("strada-rs.new"), dir.join("strada-rs")).unwrap();
        fs::create_dir(dir.join("scripts")).unwrap();
        Install { dir }
    }

    pub fn program(&self) -> PathBuf {
        PathBuf::from(self.dir.join("strada-rs"))
    }
}
