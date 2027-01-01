//! What a run started, ended with it: a process group on Unix, a job object on Windows.

use std::io;
use std::process::{Child, Command, ExitStatus};
use std::time::{Duration, Instant};

use super::Exit;

/// How long what a program started may take to end after it.
const LINGER: Duration = Duration::from_secs(2);

pub(super) use platform::{Group, exit};

impl Group {
    /// What a process that ended left running gets a moment to end too, and is ended then: true
    /// if it had to be. It would write into the files of the run that follows.
    pub(super) fn end(&self) -> io::Result<bool> {
        let started = Instant::now();
        while self.alive()? {
            if started.elapsed() > LINGER {
                self.kill()?;
                return Ok(true);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(false)
    }
}

#[cfg(unix)]
mod platform {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::Stdio;

    use super::{Child, Command, Exit, ExitStatus, io};

    /// The process group the program leads.
    pub(in super::super) struct Group(u32);

    impl Group {
        pub(in super::super) fn prepare(command: &mut Command) {
            command.process_group(0);
        }

        pub(in super::super) fn of(child: &Child) -> io::Result<Group> {
            Ok(Group(child.id()))
        }

        /// `signal` to the process and whatever it started; false when none of them is left.
        fn signal(&self, signal: &str) -> io::Result<bool> {
            Command::new("/bin/kill")
                .args([signal, "--", &format!("-{}", self.0)])
                .stderr(Stdio::null())
                .status()
                .map(|status| status.success())
        }

        pub(super) fn alive(&self) -> io::Result<bool> {
            self.signal("-0")
        }

        /// The process and whatever it started.
        pub(in super::super) fn kill(&self) -> io::Result<()> {
            self.signal("-KILL").map(drop)
        }
    }

    pub(in super::super) fn exit(status: ExitStatus, _killed: bool) -> Exit {
        Exit {
            code: status.code(),
            signal: status.signal(),
        }
    }
}

#[cfg(windows)]
mod platform {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        JobObjectBasicAccountingInformation, QueryInformationJobObject, TerminateJobObject,
    };

    use super::{Child, Command, Exit, ExitStatus, io};

    /// A job that holds the program and whatever it starts. A child it starts before it is put
    /// into the job, in the instant after its own start, is not held.
    pub(in super::super) struct Group(OwnedHandle);

    impl Group {
        pub(in super::super) fn prepare(_command: &mut Command) {}

        #[allow(unsafe_code)]
        pub(in super::super) fn of(child: &Child) -> io::Result<Group> {
            // SAFETY: null attributes and name ask for an unnamed job with the default security.
            let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if job.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: `job` is a new handle that nothing else owns.
            let job = unsafe { OwnedHandle::from_raw_handle(job) };
            // SAFETY: both handles are open for as long as the call.
            if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(Group(job))
        }

        #[allow(unsafe_code)]
        pub(super) fn alive(&self) -> io::Result<bool> {
            let mut counted = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
            // SAFETY: the buffer is the structure this class fills, of the size stated.
            let asked = unsafe {
                QueryInformationJobObject(
                    self.0.as_raw_handle(),
                    JobObjectBasicAccountingInformation,
                    (&raw mut counted).cast(),
                    size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                    std::ptr::null_mut(),
                )
            };
            if asked == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(counted.ActiveProcesses > 0)
        }

        /// The process and whatever it started.
        #[allow(unsafe_code)]
        pub(in super::super) fn kill(&self) -> io::Result<()> {
            // SAFETY: the handle is open.
            match unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) } {
                0 => Err(io::Error::last_os_error()),
                _ => Ok(()),
            }
        }
    }

    /// Windows has no signals. A run killed at its point says so as Unix does, `SIGKILL`, which
    /// the crash tests ask for.
    pub(in super::super) fn exit(status: ExitStatus, killed: bool) -> Exit {
        Exit {
            code: status.code().filter(|_| !killed),
            signal: killed.then_some(9),
        }
    }
}
