//! SOCKS5 as undici speaks it.

use std::net::IpAddr;

use crate::net::connect::{Conn, other_side_closed};
use crate::net::thrown::Thrown;

fn refused(message: impl Into<String>, code: &str) -> Thrown {
    Thrown::coded("Socks5ProxyError", message.into(), code)
}

async fn read<const N: usize>(conn: &mut Conn) -> Result<[u8; N], Thrown> {
    conn.take(N)
        .await?
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(other_side_closed)
}

/// Opens a tunnel to `host:port`; an empty user is no authentication.
pub(crate) async fn handshake(
    conn: &mut Conn,
    host: &str,
    port: u16,
    user: &str,
    password: &str,
) -> Result<(), Thrown> {
    let with_credentials = !user.is_empty() && !password.is_empty();
    let greeting: &[u8] = if with_credentials {
        &[5, 2, 2, 0]
    } else {
        &[5, 1, 0]
    };
    conn.write(greeting).await?;
    let [version, method] = read::<2>(conn).await?;
    if version != 5 {
        return Err(refused(
            format!("Invalid SOCKS version: {version}"),
            "UND_ERR_SOCKS5_VERSION",
        ));
    }
    match method {
        0 => {}
        0xff => {
            return Err(refused(
                "No acceptable authentication method",
                "UND_ERR_SOCKS5_AUTH_REJECTED",
            ));
        }
        2 if !with_credentials => {
            return Err(Thrown::coded(
                "InvalidArgumentError",
                "Username and password required for authentication",
                "UND_ERR_INVALID_ARG",
            ));
        }
        2 => {
            let length = |text: &str| {
                u8::try_from(text.as_bytes().iter().count()).map_err(|_| {
                    Thrown::coded(
                        "InvalidArgumentError",
                        "Username or password too long",
                        "UND_ERR_INVALID_ARG",
                    )
                })
            };
            let mut message = vec![1, length(user)?];
            message.extend_from_slice(user.as_bytes());
            message.push(length(password)?);
            message.extend_from_slice(password.as_bytes());
            conn.write(&message).await?;
            let [version, status] = read::<2>(conn).await?;
            if version != 1 {
                return Err(refused(
                    format!("Invalid auth sub-negotiation version: {version}"),
                    "UND_ERR_SOCKS5_AUTH_VERSION",
                ));
            }
            if status != 0 {
                return Err(refused(
                    "Authentication failed",
                    "UND_ERR_SOCKS5_AUTH_FAILED",
                ));
            }
        }
        other => {
            return Err(refused(
                format!("Unsupported authentication method: {other}"),
                "UND_ERR_SOCKS5_AUTH_METHOD",
            ));
        }
    }

    let mut message = vec![5, 1, 0];
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            message.push(1);
            message.extend_from_slice(&ip.octets());
        }
        Ok(IpAddr::V6(ip)) => {
            message.push(4);
            message.extend_from_slice(&ip.octets());
        }
        Err(_) => {
            message.push(3);
            let length = u8::try_from(host.as_bytes().iter().count()).map_err(|_| {
                Thrown::coded(
                    "InvalidArgumentError",
                    "Domain name too long (max 255 bytes)",
                    "UND_ERR_INVALID_ARG",
                )
            })?;
            message.push(length);
            message.extend_from_slice(host.as_bytes());
        }
    }
    message.extend_from_slice(&port.to_be_bytes());
    conn.write(&message).await?;

    let [version, reply, _, kind] = read::<4>(conn).await?;
    if version != 5 {
        return Err(refused(
            format!("Invalid SOCKS version in reply: {version}"),
            "UND_ERR_SOCKS5_REPLY_VERSION",
        ));
    }
    let bound = match kind {
        1 => 4,
        4 => 16,
        3 => usize::from(read::<1>(conn).await?[0]),
        other => {
            return Err(refused(
                format!("Invalid address type in reply: {other}"),
                "UND_ERR_SOCKS5_ADDR_TYPE",
            ));
        }
    };
    conn.take(bound + 2).await?.ok_or_else(other_side_closed)?;
    if reply != 0 {
        let unknown = format!("Unknown error code: {reply}");
        let said = match reply {
            1 => "General SOCKS server failure",
            2 => "Connection not allowed by ruleset",
            3 => "Network unreachable",
            4 => "Host unreachable",
            5 => "Connection refused",
            6 => "TTL expired",
            7 => "Command not supported",
            8 => "Address type not supported",
            _ => &unknown,
        };
        return Err(refused(
            format!("SOCKS5 connection failed: {said}"),
            &format!("UND_ERR_SOCKS5_REPLY_{reply}"),
        ));
    }
    Ok(())
}
