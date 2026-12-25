//! HTTP/1.1 as llhttp reads it: the head of a response and the framing of its body.

use crate::net::connect::{Conn, other_side_closed};
use crate::net::headers::Headers;
use crate::net::thrown::Thrown;

/// `--max-http-header-size`.
const MAX_HEAD: usize = 16 * 1024;

pub(crate) struct Head {
    pub status: f64,
    pub reason: String,
    /// `HTTP/1.0` closes unless it says otherwise.
    pub http10: bool,
    pub headers: Headers,
}

fn length_mismatch() -> Thrown {
    Thrown::coded(
        "ResponseContentLengthMismatchError",
        "Response body length does not match content-length header",
        "UND_ERR_RES_CONTENT_LENGTH_MISMATCH",
    )
}

fn parse_error(reason: &str) -> Thrown {
    Thrown::named(
        "HTTPParserError",
        format!("Response does not match the HTTP/1.1 protocol ({reason})"),
    )
}

/// Latin-1, as Node reads header bytes.
fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

/// One line without its `\r\n`.
async fn line(conn: &mut Conn, size: &mut usize) -> Result<Vec<u8>, Thrown> {
    let mut seen = 0;
    loop {
        let found = conn.buffer.iter().skip(seen).position(|&b| b == b'\n');
        if let Some(at) = found.map(|at| at + seen) {
            let mut line: Vec<u8> = conn.buffer.drain(..=at).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            *size += at;
            if *size > MAX_HEAD {
                return Err(overflow());
            }
            return Ok(line);
        }
        seen = conn.buffer.len();
        if *size + seen > MAX_HEAD {
            return Err(overflow());
        }
        if !conn.fill().await? {
            return Err(other_side_closed());
        }
    }
}

fn overflow() -> Thrown {
    Thrown::coded(
        "HeadersOverflowError",
        "Headers Overflow Error",
        "UND_ERR_HEADERS_OVERFLOW",
    )
}

/// The next response head.
pub(crate) async fn read_head(conn: &mut Conn) -> Result<Head, Thrown> {
    let mut size = 0;
    // What cannot be a status line fails before the line ends.
    while conn.buffer.len() < 5 {
        if !conn.fill().await? {
            return Err(other_side_closed());
        }
        let so_far = conn.buffer.iter().take(5);
        if !so_far.zip(b"HTTP/").all(|(a, b)| a == b) {
            return Err(parse_error("Expected HTTP/, RTSP/ or ICE/"));
        }
    }
    let status_line = latin1(&line(conn, &mut size).await?);
    let rest = status_line
        .strip_prefix("HTTP/")
        .ok_or_else(|| parse_error("Expected HTTP/, RTSP/ or ICE/"))?;
    let (version, rest) = rest.split_once(' ').unwrap_or((rest, ""));
    let (code, reason) = rest.split_once(' ').unwrap_or((rest, ""));
    if code.chars().count() != 3 || !code.chars().all(|c| c.is_ascii_digit()) {
        return Err(parse_error("Invalid status code"));
    }
    let status: f64 = code
        .parse()
        .map_err(|_| parse_error("Invalid status code"))?;

    let mut headers = Headers::new();
    loop {
        let raw = line(conn, &mut size).await?;
        if raw.is_empty() {
            break;
        }
        let text = latin1(&raw);
        let (name, value) = text
            .split_once(':')
            .ok_or_else(|| parse_error("Invalid header token"))?;
        let bad = |c: char| c.is_whitespace() || c.is_control();
        if name.is_empty() || name.contains(bad) {
            return Err(parse_error("Invalid header token"));
        }
        // Trailing blanks stay, as llhttp keeps them.
        headers.push(name, value.trim_start_matches([' ', '\t']));
    }
    Ok(Head {
        status,
        reason: reason.to_owned(),
        http10: version == "1.0",
        headers,
    })
}

/// How much of the connection is this body.
pub(crate) enum Framing {
    Length(u64),
    Chunked {
        /// What is left of the chunk being read.
        left: u64,
        /// npm undici 6's parser: any two bytes end a chunk, and errors carry llhttp's code.
        undici6: bool,
    },
    UntilClose,
    Done,
}

impl Framing {
    pub(crate) fn of(head: &Head, method: &str) -> Result<Self, Thrown> {
        if method == "HEAD" || matches!(head.status as u16, 101 | 204 | 205 | 304) {
            return Ok(Framing::Done);
        }
        let encoding = head.headers.get("transfer-encoding");
        if let Some(encoding) = &encoding {
            let last = encoding.rsplit(',').next().unwrap_or_default().trim();
            return Ok(if last.eq_ignore_ascii_case("chunked") {
                Framing::Chunked {
                    left: 0,
                    undici6: false,
                }
            } else {
                Framing::UntilClose
            });
        }
        let lengths = head.headers.all("content-length");
        let Some(first) = lengths.first() else {
            return Ok(Framing::UntilClose);
        };
        let first = first.trim_end_matches([' ', '\t']);
        let digits = !first.is_empty() && first.chars().all(|c| c.is_ascii_digit());
        let length = first.parse().ok().filter(|_| digits);
        let Some(length) = length else {
            // llhttp has begun on the number: undici then names what the two disagree on.
            if first.starts_with(|c: char| c.is_ascii_digit()) {
                return Err(length_mismatch());
            }
            return Err(parse_error("Invalid character in Content-Length"));
        };
        if lengths.len() > 1 {
            return Err(length_mismatch());
        }
        Ok(if length == 0 {
            Framing::Done
        } else {
            Framing::Length(length)
        })
    }

    /// The parser of the pinned transport's undici.
    pub(crate) fn for_undici6(mut self) -> Self {
        if let Framing::Chunked { undici6, .. } = &mut self {
            *undici6 = true;
        }
        self
    }

    pub(crate) fn done(&self) -> bool {
        matches!(self, Framing::Done)
    }

    /// Up to `limit` bytes of what is buffered or arrives next.
    async fn some(conn: &mut Conn, limit: u64) -> Result<Vec<u8>, Thrown> {
        if conn.buffer.is_empty() && !conn.fill().await? {
            return Err(other_side_closed());
        }
        let limit = usize::try_from(limit).unwrap_or(usize::MAX);
        let take = conn.buffer.len().min(limit);
        Ok(conn.buffer.drain(..take).collect())
    }

    /// The next piece of the body; `None` at its end.
    pub(crate) async fn next(&mut self, conn: &mut Conn) -> Result<Option<Vec<u8>>, Thrown> {
        let mut size = 0;
        match self {
            Framing::Done => Ok(None),
            Framing::Length(left) => {
                let data = Self::some(conn, *left).await?;
                *left -= data.len() as u64;
                if *left == 0 {
                    *self = Framing::Done;
                }
                Ok(Some(data))
            }
            Framing::UntilClose => {
                if conn.buffer.is_empty() && !conn.fill().await? {
                    *self = Framing::Done;
                    return Ok(None);
                }
                Ok(Some(std::mem::take(&mut conn.buffer)))
            }
            Framing::Chunked { left, undici6 } => {
                if *left == 0 {
                    let text = latin1(&line(conn, &mut size).await?);
                    let digits = text.split(';').next().unwrap_or_default();
                    let hex = !digits.is_empty() && digits.chars().all(|c| c.is_ascii_hexdigit());
                    *left = u64::from_str_radix(digits, 16)
                        .ok()
                        .filter(|_| hex)
                        .ok_or_else(|| {
                            let mut error = parse_error("Invalid character in chunk size");
                            if let (true, Thrown::Error(info)) = (*undici6, &mut error) {
                                info.code = Some("HPE_INVALID_CHUNK_SIZE".into());
                            }
                            error
                        })?;
                    if *left == 0 {
                        // Trailers, up to the empty line.
                        while !line(conn, &mut size).await?.is_empty() {}
                        *self = Framing::Done;
                        return Ok(None);
                    }
                }
                let data = Self::some(conn, *left).await?;
                *left -= data.len() as u64;
                if *left == 0 {
                    if *undici6 {
                        let mut skipped = 0;
                        while skipped < 2 {
                            skipped += Self::some(conn, 2 - skipped).await?.len() as u64;
                        }
                    } else if !line(conn, &mut size).await?.is_empty() {
                        return Err(parse_error("Expected LF after chunk data"));
                    }
                }
                Ok(Some(data))
            }
        }
    }
}
