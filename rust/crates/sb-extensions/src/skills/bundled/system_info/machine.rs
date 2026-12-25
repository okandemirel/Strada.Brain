//! `node:os` on this machine, read as libuv reads it.
#![allow(unsafe_code)]

use std::ffi::CStr;
use std::net::{Ipv4Addr, Ipv6Addr};

use sb_contracts::AppError;

use super::{Machine, NetworkAddress};

/// A `SystemError` of a call of libuv, which gives Node a number it has no name for.
fn failed(call: &str) -> AppError {
    let code = std::io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or_default();
    let reason = format!("Unknown system error {code}");
    let mut error = AppError::new(format!(
        "A system error occurred: {call} returned {reason} ({reason})"
    ));
    error.name = "SystemError".to_owned();
    error.code = Some("ERR_SYSTEM_ERROR".to_owned());
    error
}

pub struct SystemMachine;

/// Reads `/proc` where it can, else asks the kernel; a CPU list that cannot be read is empty.
#[cfg(target_os = "linux")]
mod host {
    use super::{AppError, failed};

    fn read(path: &str) -> Option<String> {
        let bytes = std::fs::read(path).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn numbers(text: &str) -> impl Iterator<Item = f64> {
        text.split_ascii_whitespace()
            .map_while(|word| word.parse().ok())
    }

    fn sysinfo() -> Option<libc::sysinfo> {
        // SAFETY: `sysinfo` fills the struct, which is plain numbers, or fails.
        let mut info: libc::sysinfo = unsafe { std::mem::zeroed() };
        // SAFETY: as above.
        (unsafe { libc::sysinfo(&raw mut info) } == 0).then_some(info)
    }

    pub fn uptime() -> Result<f64, AppError> {
        uptime_of(read("/proc/uptime").as_deref())
    }

    pub(super) fn uptime_of(uptime: Option<&str>) -> Result<f64, AppError> {
        if let Some(seconds) = uptime.and_then(|text| numbers(text).next()) {
            return Ok(seconds);
        }
        let mut now = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `clock_gettime` fills the struct or fails.
        if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &raw mut now) } != 0 {
            return Err(failed("uv_uptime"));
        }
        Ok(now.tv_sec as f64)
    }

    pub fn loadavg() -> [f64; 3] {
        loadavg_of(read("/proc/loadavg").as_deref())
    }

    pub(super) fn loadavg_of(loadavg: Option<&str>) -> [f64; 3] {
        let read: Vec<f64> = loadavg.into_iter().flat_map(numbers).take(3).collect();
        read.try_into().unwrap_or_else(|_| {
            sysinfo().map_or([0.0; 3], |info| {
                info.loads.map(|load| load as f64 / 65536.0)
            })
        })
    }

    pub fn cpus() -> Vec<String> {
        cpus_of(
            &read("/proc/stat").unwrap_or_default(),
            &read("/proc/cpuinfo").unwrap_or_default(),
        )
    }

    pub(super) fn cpus_of(stat: &str, info: &str) -> Vec<String> {
        let online = stat
            .lines()
            .filter_map(|line| line.strip_prefix("cpu")?.split(' ').next()?.parse().ok())
            .collect::<Vec<usize>>();
        let mut models = vec!["unknown".to_owned(); online.len()];
        let mut processor = None;
        for line in info.lines() {
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            match key.trim_end() {
                "processor" => processor = value.trim().parse::<usize>().ok(),
                "model name" => {
                    let at = processor.and_then(|p| online.iter().position(|&n| n == p));
                    if let Some(model) = at.and_then(|at| models.get_mut(at)) {
                        value.strip_prefix(' ').unwrap_or(value).clone_into(model);
                    }
                }
                _ => {}
            }
        }
        models
    }

    /// The bytes of a line of `/proc/meminfo`.
    fn meminfo(text: &str, key: &str) -> Option<f64> {
        let rest = text
            .lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))?;
        numbers(rest).next().map(|kb| kb * 1024.0)
    }

    pub fn totalmem() -> f64 {
        totalmem_of(&read("/proc/meminfo").unwrap_or_default())
    }

    pub(super) fn totalmem_of(text: &str) -> f64 {
        meminfo(text, "MemTotal").unwrap_or_else(|| {
            sysinfo().map_or(0.0, |info| info.totalram as f64 * f64::from(info.mem_unit))
        })
    }

    pub fn freemem() -> f64 {
        freemem_of(&read("/proc/meminfo").unwrap_or_default())
    }

    pub(super) fn freemem_of(text: &str) -> f64 {
        meminfo(text, "MemAvailable").unwrap_or_else(|| {
            sysinfo().map_or(0.0, |info| info.freeram as f64 * f64::from(info.mem_unit))
        })
    }
}

#[cfg(target_os = "macos")]
mod host {
    use super::{AppError, CStr, failed};

    fn sysctl<T: Copy>(name: &CStr, mut value: T) -> Result<T, AppError> {
        let mut size = size_of::<T>();
        // SAFETY: `value` has `size` bytes, and `sysctlbyname` writes no more.
        let done = unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                (&raw mut value).cast(),
                &raw mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if done == 0 {
            Ok(value)
        } else {
            Err(failed("sysctlbyname"))
        }
    }

    pub fn uptime() -> Result<f64, AppError> {
        let zero = libc::timeval {
            tv_sec: 0,
            tv_usec: 0,
        };
        let booted = sysctl(c"kern.boottime", zero)?;
        // SAFETY: `time` with a null pointer only returns the time.
        let now = unsafe { libc::time(std::ptr::null_mut()) };
        Ok((now - booted.tv_sec) as f64)
    }

    pub fn loadavg() -> [f64; 3] {
        let mut loads = [0.0; 3];
        // SAFETY: the array holds the three numbers asked for.
        if unsafe { libc::getloadavg(loads.as_mut_ptr(), 3) } != 3 {
            return [0.0; 3];
        }
        loads
    }

    pub fn cpus() -> Vec<String> {
        let model = sysctl(c"machdep.cpu.brand_string", [0_u8; 512])
            .or_else(|_| sysctl(c"hw.model", [0_u8; 512]));
        let (Ok(model), Ok(count)) = (model, sysctl(c"hw.logicalcpu", 0_u32)) else {
            return Vec::new();
        };
        let model = CStr::from_bytes_until_nul(&model).map_or_else(
            |_| "unknown".to_owned(),
            |s| s.to_string_lossy().into_owned(),
        );
        vec![model; count as usize]
    }

    pub fn totalmem() -> f64 {
        sysctl(c"hw.memsize", 0_u64).map_or(0.0, |bytes| bytes as f64)
    }

    /// The pages the kernel calls free, the speculative ones among them.
    #[allow(deprecated)] // `libc` points to another crate for `mach_host_self`.
    pub fn freemem() -> f64 {
        let mut count = libc::HOST_VM_INFO64_COUNT;
        // SAFETY: `host_statistics64` fills the struct, which is plain numbers and as long as
        // `count` says, or fails; `sysconf` only reads its argument.
        unsafe {
            let mut info: libc::vm_statistics64 = std::mem::zeroed();
            let done = libc::host_statistics64(
                libc::mach_host_self(),
                libc::HOST_VM_INFO64,
                (&raw mut info).cast(),
                &raw mut count,
            );
            if done != libc::KERN_SUCCESS {
                return 0.0;
            }
            f64::from(info.free_count) * libc::sysconf(libc::_SC_PAGESIZE) as f64
        }
    }
}

/// As libuv writes it: an IPv4-compatible address ends in its IPv4 part.
fn ipv6_text(address: Ipv6Addr) -> String {
    match address.segments() {
        [0, 0, 0, 0, 0, 0, high, low] if high != 0 => {
            let [a, b] = high.to_be_bytes();
            let [c, d] = low.to_be_bytes();
            format!("::{}", Ipv4Addr::new(a, b, c, d))
        }
        _ => address.to_string(),
    }
}

/// The IPv4 or IPv6 address of `address`; `None` of any other family.
///
/// # Safety
/// `address` is null or points to a socket address of the family it names.
unsafe fn ip(address: *const libc::sockaddr) -> Option<(&'static str, String)> {
    // SAFETY: the caller's contract.
    let family = i32::from(unsafe { address.as_ref() }?.sa_family);
    match family {
        libc::AF_INET => {
            // SAFETY: an `AF_INET` address is a `sockaddr_in`.
            let v4 = unsafe { std::ptr::read_unaligned(address.cast::<libc::sockaddr_in>()) };
            let octets = v4.sin_addr.s_addr.to_ne_bytes();
            Some(("IPv4", Ipv4Addr::from(octets).to_string()))
        }
        libc::AF_INET6 => {
            // SAFETY: an `AF_INET6` address is a `sockaddr_in6`.
            let v6 = unsafe { std::ptr::read_unaligned(address.cast::<libc::sockaddr_in6>()) };
            Some(("IPv6", ipv6_text(Ipv6Addr::from(v6.sin6_addr.s6_addr))))
        }
        _ => None,
    }
}

impl Machine for SystemMachine {
    fn uptime(&self) -> Result<f64, AppError> {
        host::uptime()
    }

    fn loadavg(&self) -> Result<[f64; 3], AppError> {
        Ok(host::loadavg())
    }

    fn cpus(&self) -> Result<Vec<String>, AppError> {
        Ok(host::cpus())
    }

    fn totalmem(&self) -> Result<f64, AppError> {
        Ok(host::totalmem())
    }

    fn freemem(&self) -> Result<f64, AppError> {
        Ok(host::freemem())
    }

    fn network_interfaces(&self) -> Result<Vec<(String, Vec<NetworkAddress>)>, AppError> {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        // SAFETY: `getifaddrs` writes the head of a list that `freeifaddrs` releases below.
        if unsafe { libc::getifaddrs(&raw mut list) } != 0 {
            return Err(failed("uv_interface_addresses"));
        }
        let up = (libc::IFF_UP | libc::IFF_RUNNING) as u32;
        let mut found: Vec<(String, Vec<NetworkAddress>)> = Vec::new();
        let mut next = list;
        // SAFETY: each link is null or an entry of the list, alive until it is released.
        while let Some(entry) = unsafe { next.as_ref() } {
            next = entry.ifa_next;
            if entry.ifa_flags & up != up {
                continue;
            }
            // SAFETY: the address of an entry is of the family it names.
            let Some((family, address)) = (unsafe { ip(entry.ifa_addr) }) else {
                continue;
            };
            // SAFETY: the name of an entry is a NUL-ended string.
            let name = unsafe { CStr::from_ptr(entry.ifa_name) }
                .to_string_lossy()
                .into_owned();
            let address = NetworkAddress {
                family: family.to_owned(),
                address,
                internal: entry.ifa_flags & libc::IFF_LOOPBACK as u32 != 0,
            };
            match found.iter_mut().find(|(known, _)| *known == name) {
                Some((_, addresses)) => addresses.push(address),
                None => found.push((name, vec![address])),
            }
        }
        // SAFETY: the list `getifaddrs` gave, released once.
        unsafe { libc::freeifaddrs(list) };
        Ok(found)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn writes_ipv6_addresses_as_libuv_does() {
        // What `new net.SocketAddress({ address, family: "ipv6" }).address` gives in Node 26.
        for (address, written) in [
            ("::", "::"),
            ("::1", "::1"),
            ("::5", "::5"),
            ("::a00:5", "::10.0.0.5"),
            ("::1:0", "::0.1.0.0"),
            ("::ffff:a00:6", "::ffff:10.0.0.6"),
            ("::fffe:1:2", "::fffe:1:2"),
            ("::1:2:3", "::1:2:3"),
            ("2001:db8:0:1:0:1:0:1", "2001:db8:0:1:0:1:0:1"),
        ] {
            assert_eq!(ipv6_text(address.parse().unwrap()), written);
        }
    }

    /// Node 26 with an empty `/proc`: the kernel answers, and there are no CPUs.
    #[cfg(target_os = "linux")]
    #[test]
    fn reads_what_it_can_without_proc() {
        assert!(host::uptime_of(None).unwrap() > 0.0);
        assert!(host::cpus_of("", "").is_empty());
        assert!(host::totalmem_of("") >= host::freemem_of(""));
        assert!(host::freemem_of("") > 0.0);
        assert!(host::loadavg_of(None).iter().all(|load| *load >= 0.0));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn takes_the_numbers_of_proc_as_they_stand() {
        assert_eq!(host::uptime_of(Some("1461.65 5307.30\n")).unwrap(), 1461.65);
        assert_eq!(
            host::loadavg_of(Some("0.23 0.46 12.36 1/160 32682\n")),
            [0.23, 0.46, 12.36]
        );
    }
}
