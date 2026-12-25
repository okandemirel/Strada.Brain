//! `node:os` on this machine, read as libuv reads it.
#![allow(unsafe_code)]

use std::ffi::CStr;
use std::net::{Ipv4Addr, Ipv6Addr};

use sb_contracts::AppError;

use super::{Machine, NetworkAddress};

/// A `SystemError` of a call of libuv.
fn failed(call: &str) -> AppError {
    let mut error = AppError::new(format!(
        "A system error occurred: {call} returned {}",
        std::io::Error::last_os_error()
    ));
    error.name = "SystemError".to_owned();
    error.code = Some("ERR_SYSTEM_ERROR".to_owned());
    error
}

pub struct SystemMachine;

#[cfg(target_os = "linux")]
mod host {
    use super::{AppError, failed};

    fn read(path: &str, call: &str) -> Result<String, AppError> {
        std::fs::read(path)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .map_err(|_| failed(call))
    }

    pub fn uptime() -> Result<f64, AppError> {
        read("/proc/uptime", "uv_uptime")?
            .split_ascii_whitespace()
            .next()
            .and_then(|seconds| seconds.parse::<f64>().ok())
            .map(f64::floor)
            .ok_or_else(|| failed("uv_uptime"))
    }

    pub fn loadavg() -> [f64; 3] {
        // SAFETY: `sysinfo` fills the struct, which is plain numbers, or fails.
        let mut info: libc::sysinfo = unsafe { std::mem::zeroed() };
        // SAFETY: as above.
        if unsafe { libc::sysinfo(&raw mut info) } != 0 {
            return [0.0; 3];
        }
        info.loads.map(|load| load as f64 / 65536.0)
    }

    pub fn cpus() -> Result<Vec<String>, AppError> {
        let online = read("/proc/stat", "uv_cpu_info")?
            .lines()
            .filter_map(|line| line.strip_prefix("cpu")?.split(' ').next()?.parse().ok())
            .collect::<Vec<usize>>();
        let mut models = vec!["unknown".to_owned(); online.len()];
        let info = read("/proc/cpuinfo", "uv_cpu_info").unwrap_or_default();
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
        Ok(models)
    }

    fn meminfo(key: &str) -> Result<f64, AppError> {
        read("/proc/meminfo", "uv_get_free_memory")?
            .lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))
            .and_then(|rest| rest.split_ascii_whitespace().next()?.parse::<f64>().ok())
            .map(|kb| kb * 1024.0)
            .ok_or_else(|| failed("uv_get_free_memory"))
    }

    pub fn totalmem() -> Result<f64, AppError> {
        meminfo("MemTotal")
    }

    pub fn freemem() -> Result<f64, AppError> {
        meminfo("MemAvailable")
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

    pub fn cpus() -> Result<Vec<String>, AppError> {
        let brand = sysctl(c"machdep.cpu.brand_string", [0_u8; 512])
            .or_else(|_| sysctl(c"hw.model", [0_u8; 512]))?;
        let model = CStr::from_bytes_until_nul(&brand).map_or_else(
            |_| "unknown".to_owned(),
            |s| s.to_string_lossy().into_owned(),
        );
        let count = sysctl(c"hw.logicalcpu", 0_u32)?;
        Ok(vec![model; count as usize])
    }

    pub fn totalmem() -> Result<f64, AppError> {
        Ok(sysctl(c"hw.memsize", 0_u64)? as f64)
    }

    pub fn freemem() -> Result<f64, AppError> {
        let pages = sysctl(c"vm.page_free_count", 0_u32)?;
        // SAFETY: `sysconf` only reads its argument.
        let size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        Ok(f64::from(pages) * size as f64)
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
            Some(("IPv6", Ipv6Addr::from(v6.sin6_addr.s6_addr).to_string()))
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
        host::cpus()
    }

    fn totalmem(&self) -> Result<f64, AppError> {
        host::totalmem()
    }

    fn freemem(&self) -> Result<f64, AppError> {
        host::freemem()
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
