//! `node:os` on Windows, read as libuv reads it.
#![allow(unsafe_code)]

use std::net::{Ipv4Addr, Ipv6Addr};

use sb_contracts::AppError;
use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_NO_DATA, ERROR_SUCCESS};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses,
    IF_TYPE_SOFTWARE_LOOPBACK, IP_ADAPTER_ADDRESSES_LH,
};
use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows_sys::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6,
};
use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows_sys::Win32::System::SystemInformation::{
    GetSystemInfo, GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX, SYSTEM_INFO,
};

use super::{Machine, NetworkAddress};

/// A `SystemError` of a call of libuv, which gives Node a number it has no name for.
fn failed(call: &str, code: u32) -> AppError {
    let reason = format!("Unknown system error {code}");
    let mut error = AppError::new(format!(
        "A system error occurred: {call} returned {reason} ({reason})"
    ));
    error.name = "SystemError".to_owned();
    error.code = Some("ERR_SYSTEM_ERROR".to_owned());
    error
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The text before the first null, of a null-terminated string of the system.
///
/// # Safety
/// `text` is null or points to a null-terminated string.
unsafe fn narrow(text: *const u16) -> String {
    if text.is_null() {
        return String::new();
    }
    let mut length = 0;
    // SAFETY: the caller's contract: every unit up to the null is readable.
    while unsafe { *text.add(length) } != 0 {
        length += 1;
    }
    // SAFETY: the `length` units just read.
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) })
}

fn memory() -> Result<MEMORYSTATUSEX, u32> {
    // SAFETY: plain numbers, for which zero is a value.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: the struct says its own length.
    if unsafe { GlobalMemoryStatusEx(&raw mut status) } == 0 {
        return Err(std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or_default() as u32);
    }
    Ok(status)
}

/// The name of processor `index`; empty where the registry has none.
fn processor_name(index: u32) -> String {
    let key = wide(&format!(
        r"HARDWARE\DESCRIPTION\System\CentralProcessor\{index}"
    ));
    let value = wide("ProcessorNameString");
    let mut into = [0_u16; 256];
    let mut bytes = size_of_val(&into) as u32;
    // SAFETY: both names end in a null, and `bytes` is the size of `into`.
    let read = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            into.as_mut_ptr().cast(),
            &raw mut bytes,
        )
    };
    if read != ERROR_SUCCESS {
        return String::new();
    }
    let length = into.iter().position(|&u| u == 0).unwrap_or(into.len());
    String::from_utf16_lossy(into.get(..length).unwrap_or_default())
}

/// The IPv4 or IPv6 address of `address`; `None` of any other family.
///
/// # Safety
/// `address` is null or points to a socket address of the family it names.
unsafe fn ip(address: *const SOCKADDR) -> Option<(&'static str, String)> {
    // SAFETY: the caller's contract.
    let family = unsafe { address.as_ref() }?.sa_family;
    match family {
        AF_INET => {
            // SAFETY: an `AF_INET` address is a `SOCKADDR_IN`.
            let v4 = unsafe { std::ptr::read_unaligned(address.cast::<SOCKADDR_IN>()) };
            // SAFETY: every form of the union is the same four bytes.
            let octets = unsafe { v4.sin_addr.S_un.S_addr }.to_ne_bytes();
            Some(("IPv4", Ipv4Addr::from(octets).to_string()))
        }
        AF_INET6 => {
            // SAFETY: an `AF_INET6` address is a `SOCKADDR_IN6`.
            let v6 = unsafe { std::ptr::read_unaligned(address.cast::<SOCKADDR_IN6>()) };
            // SAFETY: every form of the union is the same sixteen bytes.
            let octets = unsafe { v6.sin6_addr.u.Byte };
            Some(("IPv6", Ipv6Addr::from(octets).to_string()))
        }
        _ => None,
    }
}

/// `os.networkInterfaces()`: the adapters that are up and have an address.
fn interfaces() -> Result<Vec<(String, Vec<NetworkAddress>)>, AppError> {
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size = 16 * 1024_u32;
    // In whole words, so that the list is aligned.
    let mut buffer: Vec<u64>;
    loop {
        buffer = vec![0; size.div_ceil(8) as usize];
        // SAFETY: the buffer has at least `size` bytes.
        let done = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_UNSPEC),
                flags,
                std::ptr::null(),
                buffer.as_mut_ptr().cast(),
                &raw mut size,
            )
        };
        match done {
            ERROR_SUCCESS => break,
            ERROR_BUFFER_OVERFLOW => {}
            ERROR_NO_DATA => return Ok(Vec::new()),
            code => return Err(failed("uv_interface_addresses", code)),
        }
    }
    let mut found: Vec<(String, Vec<NetworkAddress>)> = Vec::new();
    let mut next: *const IP_ADAPTER_ADDRESSES_LH = buffer.as_ptr().cast();
    // SAFETY: each link is null or an adapter inside `buffer`, which lives until the end.
    while let Some(adapter) = unsafe { next.as_ref() } {
        next = adapter.Next;
        if adapter.OperStatus != IfOperStatusUp || adapter.FirstUnicastAddress.is_null() {
            continue;
        }
        // SAFETY: the friendly name of an adapter is a null-terminated string.
        let name = unsafe { narrow(adapter.FriendlyName) };
        let internal = adapter.IfType == IF_TYPE_SOFTWARE_LOOPBACK;
        let mut unicast = adapter.FirstUnicastAddress;
        // SAFETY: as for the adapters.
        while let Some(entry) = unsafe { unicast.as_ref() } {
            unicast = entry.Next;
            // SAFETY: the address of an entry is of the family it names.
            let Some((family, address)) = (unsafe { ip(entry.Address.lpSockaddr) }) else {
                continue;
            };
            let address = NetworkAddress {
                family: family.to_owned(),
                address,
                internal,
            };
            match found.iter_mut().find(|(known, _)| *known == name) {
                Some((_, addresses)) => addresses.push(address),
                None => found.push((name.clone(), vec![address])),
            }
        }
    }
    Ok(found)
}

pub struct SystemMachine;

impl Machine for SystemMachine {
    fn uptime(&self) -> Result<f64, AppError> {
        // SAFETY: takes nothing and cannot fail.
        Ok(unsafe { GetTickCount64() } as f64 / 1000.0)
    }

    /// Windows has no load average, and libuv says zeros.
    fn loadavg(&self) -> Result<[f64; 3], AppError> {
        Ok([0.0; 3])
    }

    fn cpus(&self) -> Result<Vec<String>, AppError> {
        // SAFETY: plain numbers and pointers, for which zero is a value.
        let mut info: SYSTEM_INFO = unsafe { std::mem::zeroed() };
        // SAFETY: the call fills the struct.
        unsafe { GetSystemInfo(&raw mut info) };
        Ok((0..info.dwNumberOfProcessors).map(processor_name).collect())
    }

    fn totalmem(&self) -> Result<f64, AppError> {
        memory()
            .map(|m| m.ullTotalPhys as f64)
            .map_err(|code| failed("uv_get_total_memory", code))
    }

    fn freemem(&self) -> Result<f64, AppError> {
        memory()
            .map(|m| m.ullAvailPhys as f64)
            .map_err(|code| failed("uv_get_free_memory", code))
    }

    fn network_interfaces(&self) -> Result<Vec<(String, Vec<NetworkAddress>)>, AppError> {
        interfaces()
    }
}
