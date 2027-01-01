//! `collectDefaultMetrics`: the `process_*` series a Rust process can measure. The `nodejs_*`
//! series describe the Node process and are not here (see `RECORD-W10-WEB4.md`).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::OnceLock;

use sb_rt::{date_now, process_uptime};

use super::registry::{Kind, Metric, Scalar};

/// `process.cpuUsage()`: user and system time, in microseconds.
#[cfg(unix)]
fn cpu_usage() -> (f64, f64) {
    // SAFETY: `rusage` is plain numbers, for which zero is a value.
    #[allow(unsafe_code)]
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: the pointer is to a `rusage` that lives across the call.
    #[allow(unsafe_code)]
    let failed = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } != 0;
    if failed {
        return (0.0, 0.0);
    }
    let micros = |time: libc::timeval| time.tv_sec as f64 * 1e6 + time.tv_usec as f64;
    (micros(usage.ru_utime), micros(usage.ru_stime))
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn cpu_usage() -> (f64, f64) {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    // SAFETY: four structures of numbers, for which zero is a value.
    let mut times: [FILETIME; 4] = unsafe { std::mem::zeroed() };
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: the pointers are to locals that live across the call.
    let read = unsafe { GetProcessTimes(GetCurrentProcess(), created, exited, kernel, user) };
    if read == 0 {
        return (0.0, 0.0);
    }
    // In units of 100 nanoseconds.
    let micros = |time: &FILETIME| {
        (u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)) as f64 / 10.0
    };
    (micros(user), micros(kernel))
}

/// `Math.round(Date.now() / 1000 - process.uptime())`, taken once.
fn start_seconds() -> f64 {
    static START: OnceLock<f64> = OnceLock::new();
    *START.get_or_init(|| (date_now() / 1000.0 - process_uptime() + 0.5).floor())
}

/// The fields of `/proc/self/status` in bytes, by name.
#[cfg(target_os = "linux")]
fn status_bytes() -> Option<impl Fn(&str) -> Option<f64>> {
    let text = std::fs::read_to_string("/proc/self/status").ok()?;
    Some(move |name: &str| {
        let line = text.lines().find(|line| line.starts_with(name))?;
        let value = sb_js::trim(line.split(':').nth(1)?);
        let number = value.strip_suffix(" kB")?;
        Some(sb_js::number::to_number(number) * 1024.0)
    })
}

/// `process.memoryUsage().rss`.
#[cfg(target_os = "linux")]
pub fn resident_bytes() -> Option<f64> {
    status_bytes()?("VmRSS")
}

/// `process.memoryUsage().rss`.
#[cfg(target_os = "macos")]
pub fn resident_bytes() -> Option<f64> {
    // SAFETY: `proc_taskinfo` is plain numbers, for which zero is a value.
    #[allow(unsafe_code)]
    let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
    let buffer = std::ptr::from_mut(&mut info).cast::<libc::c_void>();
    // SAFETY: the buffer is `info`, and `size` its size.
    #[allow(unsafe_code)]
    let filled =
        unsafe { libc::proc_pidinfo(libc::getpid(), libc::PROC_PIDTASKINFO, 0, buffer, size) };
    (filled == size).then_some(info.pti_resident_size as f64)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn resident_bytes() -> Option<f64> {
    None
}

/// The soft limit of `Max open files`, read once; no series where `/proc` cannot say.
fn max_fds() -> Option<f64> {
    static MAX: OnceLock<Option<f64>> = OnceLock::new();
    *MAX.get_or_init(|| {
        let limits = std::fs::read_to_string("/proc/self/limits").ok()?;
        let line = limits.lines().find(|l| l.starts_with("Max open files"))?;
        // `line.split(/  +/)[1]`.
        let mut parts = line.split("  ").filter(|part| !part.is_empty());
        parts.next()?;
        parts.next().map(sb_js::number::to_number)
    })
}

struct Memory {
    resident: Rc<Scalar>,
    /// Linux alone: the virtual size and the data segment.
    #[cfg(target_os = "linux")]
    others: Option<[Rc<Scalar>; 2]>,
}

/// The process series, which one exporter registers and each scrape brings up to date.
pub struct ProcessMetrics {
    /// User, system and both.
    cpu: [Rc<Scalar>; 3],
    last_cpu: Cell<(f64, f64)>,
    start: Rc<Scalar>,
    memory: Memory,
    #[cfg(target_os = "linux")]
    open_fds: Option<Rc<Scalar>>,
    max_fds: Option<Rc<Scalar>>,
}

fn gauge(name: &'static str, help: &'static str) -> Rc<Scalar> {
    Scalar::new(Kind::Gauge, name, help, false)
}

fn counter(name: &'static str, help: &'static str) -> Rc<Scalar> {
    Scalar::new(Kind::Counter, name, help, false)
}

impl ProcessMetrics {
    pub fn register(registry: &mut Vec<Metric>) -> Self {
        let linux = cfg!(target_os = "linux");
        let cpu = [
            counter(
                "process_cpu_user_seconds_total",
                "Total user CPU time spent in seconds.",
            ),
            counter(
                "process_cpu_system_seconds_total",
                "Total system CPU time spent in seconds.",
            ),
            counter(
                "process_cpu_seconds_total",
                "Total user and system CPU time spent in seconds.",
            ),
        ];
        let start = gauge(
            "process_start_time_seconds",
            "Start time of the process since unix epoch in seconds.",
        );
        let resident = gauge(
            "process_resident_memory_bytes",
            "Resident memory size in bytes.",
        );
        let others = linux.then(|| {
            [
                gauge(
                    "process_virtual_memory_bytes",
                    "Virtual memory size in bytes.",
                ),
                gauge("process_heap_bytes", "Process heap size in bytes."),
            ]
        });
        let open_fds = linux.then(|| gauge("process_open_fds", "Number of open file descriptors."));
        let max_fds = max_fds().map(|_| {
            gauge(
                "process_max_fds",
                "Maximum number of open file descriptors.",
            )
        });
        let all = cpu
            .iter()
            .chain([&start, &resident])
            .chain(others.iter().flatten())
            .chain(&open_fds)
            .chain(&max_fds);
        registry.extend(all.map(|scalar| Metric::Scalar(scalar.clone())));
        start_seconds();
        Self {
            cpu,
            last_cpu: Cell::new(cpu_usage()),
            start,
            memory: Memory {
                resident,
                #[cfg(target_os = "linux")]
                others,
            },
            #[cfg(target_os = "linux")]
            open_fds,
            max_fds,
        }
    }

    /// Every series' `collect`, in the order of registration.
    pub fn collect(&self) {
        let now = cpu_usage();
        let last = self.last_cpu.replace(now);
        let (user, system) = (now.0 - last.0, now.1 - last.1);
        for (scalar, micros) in self.cpu.iter().zip([user, system, user + system]) {
            // Never infinite, so never refused.
            let _ = scalar.inc(&[], micros / 1e6);
        }
        self.start.set(&[], start_seconds());
        self.collect_memory();
        #[cfg(target_os = "linux")]
        if let Some(open) = &self.open_fds
            && let Ok(entries) = std::fs::read_dir("/proc/self/fd")
        {
            // Less the one the listing itself holds.
            open.set(&[], entries.count() as f64 - 1.0);
        }
        if let (Some(gauge), Some(limit)) = (&self.max_fds, max_fds()) {
            gauge.set(&[], limit);
        }
    }

    #[cfg(target_os = "linux")]
    fn collect_memory(&self) {
        let (Some(read), Some([size, data])) = (status_bytes(), &self.memory.others) else {
            return;
        };
        let targets = [
            (&self.memory.resident, "VmRSS"),
            (size, "VmSize"),
            (data, "VmData"),
        ];
        for (gauge, field) in targets {
            // A missing field throws in `set`, and the rest keep what they had.
            let Some(bytes) = read(field) else { return };
            gauge.set(&[], bytes);
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn collect_memory(&self) {
        if let Some(bytes) = resident_bytes() {
            self.memory.resident.set(&[], bytes);
        }
    }
}
