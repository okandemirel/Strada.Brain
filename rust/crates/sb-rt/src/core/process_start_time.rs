//! `core/process-start-time.ts`: what tells a lock's writer apart from a later process that the
//! system gave the same pid.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use sb_js::{date, last_index_of16, number, slice16, trim};

/// Holder start times within this margin are the same process (clock and tick rounding).
pub const START_TIME_MARGIN_MS: f64 = 5000.0;
/// `USER_HZ`: the unit of `/proc/<pid>/stat` starttime, fixed at 100 by the Linux user ABI.
const LINUX_CLOCK_TICKS_PER_SECOND: f64 = 100.0;

fn read_text(path: &str) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// When `pid` started (ms since the epoch) as the system reports it, or nothing when that
/// cannot be determined here.
pub fn read_process_start_time(pid: f64) -> Option<f64> {
    if cfg!(target_os = "linux") {
        let ticks = read_start_ticks(pid, "/proc");
        let stat = read_text("/proc/stat")?;
        let btime = stat.split('\n').find(|line| line.starts_with("btime "))?;
        let boot_seconds = number::to_number(&slice16(btime, 6, None));
        let ticks = ticks?;
        if !boot_seconds.is_finite() {
            return None;
        }
        return Some(boot_seconds * 1000.0 + (ticks * 1000.0) / LINUX_CLOCK_TICKS_PER_SECOND);
    }
    let pid = number::number_to_string(pid);
    let (command, timeout) = if cfg!(windows) {
        // Found where libuv looks for it, which is not where `std` does.
        #[cfg(windows)]
        let mut command = sb_log::win_program::std_command(
            "powershell.exe",
            None,
            sb_log::runtime_paths::env_var("PATH").as_deref(),
        )
        .ok()?;
        #[cfg(not(windows))]
        let mut command = Command::new("powershell.exe");
        sb_log::runtime_paths::apply_env(&mut command);
        command.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!("(Get-Process -Id {pid}).StartTime.ToUniversalTime().ToString('o')"),
        ]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        (command, Duration::from_secs(10))
    } else {
        // ps prints lstart in its user's language, which `Date.parse` cannot read; only C's
        // form parses.
        let mut command = Command::new("ps");
        sb_log::runtime_paths::apply_env(&mut command);
        command.args(["-o", "lstart=", "-p", &pid]).envs([
            ("LC_ALL", "C"),
            ("LANG", "C"),
            ("LC_TIME", "C"),
        ]);
        (command, Duration::from_secs(5))
    };
    let stdout = output_within(command, timeout)?;
    let parsed = date::parse(trim(&stdout));
    parsed.is_finite().then_some(parsed)
}

/// `spawnSync` with a timeout: what the child printed, when it ended well and in time.
fn output_within(mut command: Command, timeout: Duration) -> Option<String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).map(|_| bytes)
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait().ok()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    let bytes = reader.join().ok()?.ok()?;
    status
        .success()
        .then(|| String::from_utf8_lossy(&bytes).into_owned())
}

/// The fields of `<proc_root>/<pid>/stat` after `(comm) `: state is field 3 of the file.
fn stat_field(stat: &str, index: usize) -> Option<String> {
    let after = last_index_of16(stat, ")", None).map_or(1, |at| at + 2);
    let rest = slice16(stat, i64::try_from(after).unwrap_or(i64::MAX), None);
    rest.split(' ').nth(index).map(str::to_owned)
}

/// `/proc/<pid>/stat`'s starttime, field 22: the clock ticks after boot at which `pid` started.
fn read_start_ticks(pid: f64, proc_root: &str) -> Option<f64> {
    let stat = read_text(&format!(
        "{proc_root}/{}/stat",
        number::number_to_string(pid)
    ))?;
    let ticks = stat_field(&stat, 19).map_or(f64::NAN, |field| number::to_number(&field));
    ticks.is_finite().then_some(ticks)
}

/// The boot id and the start field as the file spells it, as the project write lock marks a
/// holder.
pub(crate) fn start_mark(pid: f64) -> Option<String> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let boot = read_text("/proc/sys/kernel/random/boot_id")?;
    let stat = read_text(&format!("/proc/{}/stat", number::number_to_string(pid)))?;
    let ticks = stat_field(&stat, 19)?;
    let boot = trim(&boot);
    (!boot.is_empty() && !ticks.is_empty()).then(|| format!("{boot}:{ticks}"))
}

/// When `pid` started, as `<boot id>:<clock ticks since boot>`, on Linux; nothing elsewhere or
/// when it cannot be read. Unlike the epoch time it does not move when the clock is stepped.
pub fn read_process_boot_start(pid: f64) -> Option<String> {
    read_process_boot_start_on(cfg!(target_os = "linux"), pid, "/proc")
}

/// [`read_process_boot_start`] with the platform and `/proc` given, for tests.
pub fn read_process_boot_start_on(linux: bool, pid: f64, proc_root: &str) -> Option<String> {
    if !linux {
        return None;
    }
    let boot = read_text(&format!("{proc_root}/sys/kernel/random/boot_id"))?;
    let ticks = read_start_ticks(pid, proc_root)?;
    let boot = trim(&boot);
    (!boot.is_empty()).then(|| format!("{boot}:{}", number::number_to_string(ticks)))
}

/// This process's start time, measured the way a checker will measure it.
pub fn get_process_start_time() -> f64 {
    static OWN: OnceLock<f64> = OnceLock::new();
    *OWN.get_or_init(|| {
        read_process_start_time(f64::from(std::process::id()))
            .unwrap_or_else(|| crate::date_now() - crate::process_uptime() * 1000.0)
    })
}

/// This process's [`read_process_boot_start`].
pub fn get_process_boot_start() -> Option<String> {
    static OWN: OnceLock<Option<String>> = OnceLock::new();
    OWN.get_or_init(|| read_process_boot_start(f64::from(std::process::id())))
        .clone()
}
