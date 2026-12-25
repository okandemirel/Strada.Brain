//! As much of HTTP/1.1 as a provider client needs.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};

use super::{Body, Reply, Request};

/// More than any request of the app; a larger one is a broken client.
const MAX_BODY: u64 = 64 * 1024 * 1024;
const MAX_HEAD: u64 = 64 * 1024;

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_owned())
}

/// A line without its end.
fn line(reader: &mut impl BufRead) -> io::Result<String> {
    let mut bytes = Vec::new();
    reader.take(MAX_HEAD).read_until(b'\n', &mut bytes)?;
    if bytes.pop() != Some(b'\n') {
        return Err(invalid("a line without an end"));
    }
    if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    // latin1: two bytes that differ stay two characters that differ.
    Ok(bytes.into_iter().map(char::from).collect())
}

fn append(reader: &mut impl BufRead, length: u64, to: &mut Vec<u8>) -> io::Result<()> {
    if length > MAX_BODY.saturating_sub(to.len() as u64) {
        return Err(invalid("the body is too large"));
    }
    if reader.take(length).read_to_end(to)? as u64 != length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(())
}

/// Reads a request into `request`, which keeps what was read when the rest cannot be.
/// `Ok(false)` for a connection that closed, or stayed silent, before it asked anything.
pub(super) fn read_request(stream: &TcpStream, request: &mut Request) -> io::Result<bool> {
    let mut reader = BufReader::new(stream);
    if reader.fill_buf().map_or(true, <[u8]>::is_empty) {
        return Ok(false);
    }
    let first = line(&mut reader)?;
    let mut words = first.split(' ');
    request.method = words.next().unwrap_or_default().to_owned();
    let Some(target) = words.next() else {
        return Err(invalid("not a request line"));
    };
    request.target = target.to_owned();
    loop {
        let header = line(&mut reader)?;
        if header.is_empty() {
            break;
        }
        if request.headers.len() >= 200 {
            return Err(invalid("too many headers"));
        }
        let (name, value) = header
            .split_once(':')
            .ok_or_else(|| invalid("not a header"))?;
        request.headers.push((
            name.to_ascii_lowercase(),
            value.trim_matches([' ', '\t']).to_owned(),
        ));
    }
    if request
        .header("expect")
        .is_some_and(|v| v.eq_ignore_ascii_case("100-continue"))
    {
        let mut stream = stream;
        stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
    }
    if request
        .header("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    {
        loop {
            let size = line(&mut reader)?;
            let size = size.split(';').next().unwrap_or_default().trim();
            let size = u64::from_str_radix(size, 16).map_err(|_| invalid("not a chunk size"))?;
            if size == 0 {
                // Trailers, up to the empty line.
                while !line(&mut reader)?.is_empty() {}
                break;
            }
            append(&mut reader, size, &mut request.body)?;
            line(&mut reader)?;
        }
    } else if let Some(length) = request.header("content-length") {
        let length = length.parse().map_err(|_| invalid("not a length"))?;
        append(&mut reader, length, &mut request.body)?;
    }
    Ok(true)
}

/// The words Node shows as `statusText`, for the statuses providers answer with.
fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        403 => "Forbidden",
        404 => "Not Found",
        408 => "Request Timeout",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

fn write_chunk(mut stream: &TcpStream, piece: &[u8]) -> io::Result<()> {
    // An empty chunk would be read as the end.
    if piece.is_empty() {
        return Ok(());
    }
    let mut chunk = format!("{:x}\r\n", piece.len()).into_bytes();
    chunk.extend_from_slice(piece);
    chunk.extend_from_slice(b"\r\n");
    stream.write_all(&chunk)?;
    stream.flush()
}

pub(super) fn write_reply(mut stream: &TcpStream, reply: &Reply) -> io::Result<()> {
    if matches!(reply.body, Body::Nothing) {
        return stream.shutdown(Shutdown::Write);
    }
    let mut head = format!("HTTP/1.1 {} {}\r\n", reply.status, reason(reply.status));
    for (name, value) in &reply.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("connection: close\r\n");
    match &reply.body {
        Body::Whole(body) => {
            head.push_str(&format!("content-length: {}\r\n\r\n", body.len()));
            stream.write_all(head.as_bytes())?;
            stream.write_all(body)?;
        }
        Body::Stream(pieces) | Body::Broken(pieces) => {
            head.push_str("transfer-encoding: chunked\r\n\r\n");
            stream.write_all(head.as_bytes())?;
            for piece in pieces {
                write_chunk(stream, piece)?;
            }
            if matches!(reply.body, Body::Stream(_)) {
                stream.write_all(b"0\r\n\r\n")?;
            }
        }
        Body::Paced(pieces) => {
            head.push_str("transfer-encoding: chunked\r\n\r\n");
            stream.write_all(head.as_bytes())?;
            for (silence, piece) in pieces {
                std::thread::sleep(std::time::Duration::from_millis(*silence));
                write_chunk(stream, piece)?;
            }
            stream.write_all(b"0\r\n\r\n")?;
        }
        Body::Nothing => {}
    }
    stream.flush()?;
    stream.shutdown(Shutdown::Write)
}
