//! `getaddrinfo`, as `dns.lookup` asks it, on a thread of its own.

#![cfg_attr(unix, allow(unsafe_code))]

#[cfg(unix)]
use std::ffi::CString;
#[cfg(unix)]
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr};
#[cfg(unix)]
use std::ptr;

use sb_contracts::AppError;

use super::target_policy::ResolvedAddress;

/// The longest name libuv hands on, one byte less than its buffer.
const MAX_NAME: usize = 255;

/// `libc` does not name it.
#[cfg(unix)]
const EAI_ADDRFAMILY: i32 = if cfg!(target_os = "linux") { -9 } else { 1 };

/// Node's name for what `getaddrinfo` answered; `system` is `errno` right after it.
#[cfg(unix)]
fn code_name(code: i32, system: &io::Error) -> String {
    let name = match code {
        libc::EAI_SYSTEM => {
            let reason = sb_log::node_fs::reason(system);
            return reason.split(':').next().unwrap_or_default().to_owned();
        }
        EAI_ADDRFAMILY => "EAI_ADDRFAMILY",
        libc::EAI_BADFLAGS => "EAI_BADFLAGS",
        libc::EAI_OVERFLOW => "EAI_OVERFLOW",
        libc::EAI_AGAIN => "EAI_AGAIN",
        libc::EAI_FAIL => "EAI_FAIL",
        libc::EAI_MEMORY => "EAI_MEMORY",
        libc::EAI_FAMILY => "EAI_FAMILY",
        libc::EAI_SERVICE => "EAI_SERVICE",
        libc::EAI_SOCKTYPE => "EAI_SOCKTYPE",
        _ => "ENOTFOUND",
    };
    name.to_owned()
}

/// `uv_inet_ntop`, which writes an IPv4-compatible address with its dotted quad.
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

fn failure(code: &str, hostname: &str) -> AppError {
    let mut error = AppError::new(format!("getaddrinfo {code} {hostname}"));
    error.code = Some(code.to_owned());
    error
}

/// `uv__getaddrinfo_translate_error` of Windows, and Node's name for what it gives.
#[cfg(windows)]
fn windows_code_name(error: i32) -> &'static str {
    match error {
        11002 => "EAI_AGAIN",
        10022 => "EAI_BADFLAGS",
        11003 => "EAI_FAIL",
        10047 => "EAI_FAMILY",
        8 => "EAI_MEMORY",
        11001 => "ENOTFOUND",
        10109 => "EAI_SERVICE",
        10044 => "EAI_SOCKTYPE",
        other => sb_log::node_fs::code_of_win32(other),
    }
}

/// The standard library asks `getaddrinfo` with the hints libuv gives it.
#[cfg(windows)]
#[allow(clippy::disallowed_methods)] // The limit is in bytes.
fn resolve(hostname: &str) -> Result<Vec<ResolvedAddress>, AppError> {
    use std::net::{SocketAddr, ToSocketAddrs};

    if hostname.len() > MAX_NAME {
        return Err(failure("EINVAL", hostname));
    }
    if hostname.contains('\0') {
        return Err(failure("ENOTFOUND", hostname));
    }
    let found: Vec<ResolvedAddress> = (hostname, 0_u16)
        .to_socket_addrs()
        .map_err(|e| {
            let code = e.raw_os_error().map_or("ENOTFOUND", windows_code_name);
            failure(code, hostname)
        })?
        .map(|at| match at {
            SocketAddr::V4(at) => ResolvedAddress {
                address: at.ip().to_string(),
                family: 4,
            },
            SocketAddr::V6(at) => ResolvedAddress {
                address: ipv6_text(*at.ip()),
                family: 6,
            },
        })
        .collect();
    if found.is_empty() {
        return Err(failure("ENOTFOUND", hostname));
    }
    Ok(found)
}

#[cfg(unix)]
#[allow(clippy::disallowed_methods)] // The limit is in bytes.
fn resolve(hostname: &str) -> Result<Vec<ResolvedAddress>, AppError> {
    if hostname.len() > MAX_NAME {
        return Err(failure("EINVAL", hostname));
    }
    let name = CString::new(hostname).map_err(|_| failure("ENOTFOUND", hostname))?;
    // SAFETY: a zeroed `addrinfo` is the empty hint; the two fields set are what libuv sets.
    let mut hints: libc::addrinfo = unsafe { std::mem::zeroed() };
    hints.ai_family = libc::AF_UNSPEC;
    hints.ai_socktype = libc::SOCK_STREAM;
    let mut list: *mut libc::addrinfo = ptr::null_mut();
    // SAFETY: `name` and `hints` live across the call, and `list` receives what is freed below.
    let code = unsafe { libc::getaddrinfo(name.as_ptr(), ptr::null(), &hints, &mut list) };
    if code != 0 {
        let system = io::Error::last_os_error();
        return Err(failure(&code_name(code, &system), hostname));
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
                found.push(ResolvedAddress {
                    address: ipv6_text(Ipv6Addr::from(address.sin6_addr.s6_addr)),
                    family: 6,
                });
            }
            next = entry.ai_next;
        }
        libc::freeaddrinfo(list);
    }
    if found.is_empty() {
        return Err(failure("ENOTFOUND", hostname));
    }
    Ok(found)
}

/// `net.isIP`: 4, 6 or no address. A scope may follow an IPv6 address.
pub fn ip_family(hostname: &str) -> Option<u8> {
    if hostname.parse::<Ipv4Addr>().is_ok() {
        return Some(4);
    }
    let address = match hostname.split_once('%') {
        Some((address, scope)) => {
            let taken = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | ':');
            if scope.is_empty() || !scope.chars().all(taken) {
                return None;
            }
            address
        }
        None => hostname,
    };
    address.parse::<Ipv6Addr>().is_ok().then_some(6)
}

/// `dns.lookup(hostname, { all: true })`, which answers an address with itself.
pub async fn lookup_all(hostname: String) -> Result<Vec<ResolvedAddress>, AppError> {
    if hostname.is_empty() {
        let mut error =
            AppError::new("The argument 'hostname' must be a non-empty string. Received ''");
        error.name = "TypeError".to_owned();
        error.code = Some("ERR_INVALID_ARG_VALUE".to_owned());
        return Err(error);
    }
    if let Some(family) = ip_family(&hostname) {
        return Ok(vec![ResolvedAddress {
            address: hostname,
            family,
        }]);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_written_as_node_writes_them() {
        let text = |a: &str| ipv6_text(a.parse().expect("an address"));
        assert_eq!(text("::1.2.3.4"), "::1.2.3.4");
        assert_eq!(text("::1:0"), "::0.1.0.0");
        assert_eq!(text("::0.0.1.2"), "::102");
        assert_eq!(text("::1"), "::1");
        assert_eq!(text("::"), "::");
        assert_eq!(text("::ffff:9.8.7.6"), "::ffff:9.8.7.6");
        assert_eq!(text("1:0:0:2:0:0:0:3"), "1:0:0:2::3");
    }

    #[test]
    fn literals_are_told_as_net_is_ip_tells_them() {
        for v6 in [
            "0:0::1",
            "::1%lo",
            "::1.2.3.4%x",
            "::1%a.b-c:d",
            "::A",
            "1:2:3:4:5:6:7::",
        ] {
            assert_eq!(ip_family(v6), Some(6), "{v6}");
        }
        assert_eq!(ip_family("192.0.2.1"), Some(4));
        for name in [
            "::1%",
            "::1%é",
            "::1%a_b",
            "::1%a%b",
            "1.2.3.4%lo",
            "01.2.3.4",
            "::00001",
            "1.2.3",
            "1::2::3",
            "::01.2.3.4",
            "[::1]",
            "1:2:3:4:5:6::7:8",
            "::1 ",
        ] {
            assert_eq!(ip_family(name), None, "{name}");
        }
    }

    #[test]
    fn a_literal_comes_back_as_given_and_an_empty_name_is_refused() {
        sb_rt::run(async {
            let found = lookup_all("0:0::1".to_owned()).await.expect("an address");
            assert_eq!(found.len(), 1);
            assert_eq!((found[0].address.as_str(), found[0].family), ("0:0::1", 6));
            let error = lookup_all(String::new()).await.expect_err("refused");
            assert_eq!(error.code.as_deref(), Some("ERR_INVALID_ARG_VALUE"));
            assert_eq!(
                error.message,
                "The argument 'hostname' must be a non-empty string. Received ''"
            );
        })
        .expect("a runtime");
    }

    #[test]
    fn a_name_longer_than_libuv_takes_is_einval() {
        let long = "a".repeat(256);
        let error = resolve(&long).expect_err("refused");
        assert_eq!(error.code.as_deref(), Some("EINVAL"));
        assert_eq!(error.message, format!("getaddrinfo EINVAL {long}"));
    }

    #[test]
    #[cfg(unix)] // the numbers of POSIX getaddrinfo
    fn codes_have_their_libuv_names() {
        let system = io::Error::from_raw_os_error(libc::EMFILE);
        let name = |code| code_name(code, &system);
        assert_eq!(name(libc::EAI_SYSTEM), "EMFILE");
        assert_eq!(name(EAI_ADDRFAMILY), "EAI_ADDRFAMILY");
        assert_eq!(name(libc::EAI_BADFLAGS), "EAI_BADFLAGS");
        assert_eq!(name(libc::EAI_AGAIN), "EAI_AGAIN");
        assert_eq!(name(libc::EAI_NONAME), "ENOTFOUND");
    }
}
