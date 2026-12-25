//! `getaddrinfo`, as `dns.lookup` asks it, on a thread of its own.

#![allow(unsafe_code)]

use std::ffi::{CStr, CString};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::ptr;

use sb_contracts::AppError;

use super::target_policy::ResolvedAddress;

/// Node's name for what `getaddrinfo` answered.
fn code_name(code: i32) -> &'static str {
    match code {
        libc::EAI_AGAIN => "EAI_AGAIN",
        libc::EAI_FAIL => "EAI_FAIL",
        libc::EAI_MEMORY => "EAI_MEMORY",
        libc::EAI_FAMILY => "EAI_FAMILY",
        libc::EAI_SERVICE => "EAI_SERVICE",
        libc::EAI_SOCKTYPE => "EAI_SOCKTYPE",
        _ => "ENOTFOUND",
    }
}

fn failure(code: &str, hostname: &str) -> AppError {
    let mut error = AppError::new(format!("getaddrinfo {code} {hostname}"));
    error.code = Some(code.to_owned());
    error
}

fn resolve(hostname: &str) -> Result<Vec<ResolvedAddress>, AppError> {
    let name = CString::new(hostname).map_err(|_| failure("ENOTFOUND", hostname))?;
    // SAFETY: a zeroed `addrinfo` is the empty hint; the two fields set are what libuv sets.
    let mut hints: libc::addrinfo = unsafe { std::mem::zeroed() };
    hints.ai_family = libc::AF_UNSPEC;
    hints.ai_socktype = libc::SOCK_STREAM;
    let mut list: *mut libc::addrinfo = ptr::null_mut();
    // SAFETY: `name` and `hints` live across the call, and `list` receives what is freed below.
    let code = unsafe { libc::getaddrinfo(name.as_ptr(), ptr::null(), &hints, &mut list) };
    if code != 0 {
        return Err(failure(code_name(code), hostname));
    }
    let mut found = Vec::new();
    let mut next = list;
    // SAFETY: every node and its address are valid until `freeaddrinfo`; the family says which
    // structure the address is.
    unsafe {
        while let Some(entry) = next.as_ref() {
            if entry.ai_family == libc::AF_INET {
                let address = ptr::read_unaligned(entry.ai_addr.cast::<libc::sockaddr_in>());
                found.push(ResolvedAddress {
                    address: Ipv4Addr::from(address.sin_addr.s_addr.to_ne_bytes()).to_string(),
                    family: 4,
                });
            } else if entry.ai_family == libc::AF_INET6 {
                let address = ptr::read_unaligned(entry.ai_addr.cast::<libc::sockaddr_in6>());
                let mut text = Ipv6Addr::from(address.sin6_addr.s6_addr).to_string();
                if address.sin6_scope_id != 0 {
                    let mut buffer = [0 as libc::c_char; libc::IF_NAMESIZE];
                    let named = libc::if_indextoname(address.sin6_scope_id, buffer.as_mut_ptr());
                    if !named.is_null() {
                        text.push('%');
                        text.push_str(&CStr::from_ptr(named).to_string_lossy());
                    }
                }
                found.push(ResolvedAddress {
                    address: text,
                    family: 6,
                });
            }
            next = entry.ai_next;
        }
        libc::freeaddrinfo(list);
    }
    Ok(found)
}

pub(super) async fn lookup_all(hostname: String) -> Result<Vec<ResolvedAddress>, AppError> {
    let (answer, waiting) = tokio::sync::oneshot::channel();
    let asked = hostname.clone();
    std::thread::Builder::new()
        .name("sb-dns".to_owned())
        .spawn(move || {
            // Nobody may be waiting any more.
            let _ = answer.send(resolve(&asked));
        })
        .map_err(|_| failure("EAI_AGAIN", &hostname))?;
    waiting
        .await
        .unwrap_or_else(|_| Err(failure("EAI_FAIL", &hostname)))
}
