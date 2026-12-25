//! HTTP/1.1 as llhttp reads it: the head of a response and the framing of its body.

use std::future::Future as _;
use std::task::{Context, Poll, Waker};

use sb_js::json::Value;

use crate::net::connect::{Conn, other_side_closed};
use crate::net::headers::Headers;
use crate::net::thrown::Thrown;

/// `--max-http-header-size`: the names and values of one head.
const MAX_HEAD: usize = 16 * 1024;

/// Whose parser, and whose errors.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Dialect {
    /// The undici of Node's `fetch`.
    Undici8,
    /// npm's undici, of the pinned transport: with an older llhttp.
    Undici6,
    /// `node:http`.
    Node,
}

pub(crate) struct Head {
    pub status: f64,
    pub reason: String,
    pub headers: Headers,
    /// What `Connection`, the version and the framing say.
    pub keep_alive: bool,
    /// `Connection: upgrade` and an `Upgrade`.
    pub upgrade: bool,
    dialect: Dialect,
    fields: Fields,
}

/// What the parser itself takes from the headers.
#[derive(Clone, Copy, Default)]
struct Fields {
    /// The bytes of the names and values so far.
    size: usize,
    length: Option<u64>,
    /// The length as undici adds it up: a blank after the digits counts as one.
    stated: Option<f64>,
    /// The bytes of body before the trailers.
    read: f64,
    encoded: bool,
    chunked: bool,
    close: bool,
    persist: bool,
    connection_upgrade: bool,
    upgrade: bool,
}

pub(crate) fn length_mismatch() -> Thrown {
    Thrown::coded(
        "ResponseContentLengthMismatchError",
        "Response body length does not match content-length header",
        "UND_ERR_RES_CONTENT_LENGTH_MISMATCH",
    )
}

fn overflow(dialect: Dialect) -> Thrown {
    if dialect == Dialect::Node {
        return parse_error(dialect, "Header overflow", "HPE_HEADER_OVERFLOW");
    }
    Thrown::coded(
        "HeadersOverflowError",
        "Headers Overflow Error",
        "UND_ERR_HEADERS_OVERFLOW",
    )
}

fn parse_error(dialect: Dialect, reason: &str, code: &str) -> Thrown {
    if dialect == Dialect::Node {
        return Thrown::coded("Error", format!("Parse Error: {reason}"), code);
    }
    let mut error = Thrown::named(
        "HTTPParserError",
        format!("Response does not match the HTTP/1.1 protocol ({reason})"),
    );
    // The newer one looks its code up in a table that has none.
    if let (Dialect::Undici6, Thrown::Error(info)) = (dialect, &mut error) {
        info.code = Some(Value::from(code));
    }
    error
}

/// Latin-1, as Node reads header bytes.
fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

fn token(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

/// The names the parser itself reads.
fn known(name: &[u8]) -> bool {
    const KNOWN: [&[u8]; 5] = [
        b"connection",
        b"content-length",
        b"proxy-connection",
        b"transfer-encoding",
        b"upgrade",
    ];
    KNOWN.contains(&name.to_ascii_lowercase().as_slice())
}

/// What a header value may hold.
fn visible(byte: u8) -> bool {
    byte == b'\t' || (byte >= 0x20 && byte != 0x7f)
}

/// One pass over the bytes as they arrive: what is wrong is refused at its first byte.
struct Cursor<'a> {
    conn: &'a mut Conn,
    at: usize,
    dialect: Dialect,
}

impl Cursor<'_> {
    /// The next byte, not yet taken.
    async fn peek(&mut self) -> Result<u8, Thrown> {
        loop {
            if let Some(byte) = self.conn.buffer.get(self.at) {
                return Ok(*byte);
            }
            if !self.conn.fill().await? {
                return Err(other_side_closed());
            }
        }
    }

    async fn next(&mut self) -> Result<u8, Thrown> {
        let byte = self.peek().await?;
        self.at += 1;
        Ok(byte)
    }

    async fn expect(&mut self, byte: u8, otherwise: (&str, &str)) -> Result<(), Thrown> {
        if self.next().await? == byte {
            return Ok(());
        }
        Err(self.refuse(otherwise))
    }

    fn refuse(&self, (reason, code): (&str, &str)) -> Thrown {
        parse_error(self.dialect, reason, code)
    }

    /// Takes what was read out of the connection.
    fn done(self) {
        self.conn.buffer.drain(..self.at);
    }

    /// What follows a `\r` that ends a line: the older parser takes any byte for the `\n`.
    async fn line_end(&mut self, otherwise: (&str, &str)) -> Result<(), Thrown> {
        if self.next().await? == b'\n' || self.dialect == Dialect::Undici6 {
            return Ok(());
        }
        Err(self.refuse(otherwise))
    }

    /// Header lines up to and with the empty one.
    async fn fields(&mut self, fields: &mut Fields, headers: &mut Headers) -> Result<(), Thrown> {
        const TOKEN: (&str, &str) = ("Invalid header token", "HPE_INVALID_HEADER_TOKEN");
        const FIELD: (&str, &str) = ("Invalid header field char", "HPE_INVALID_HEADER_TOKEN");
        let older = self.dialect == Dialect::Undici6;
        loop {
            let mut name = Vec::new();
            loop {
                match self.next().await? {
                    b'\r' if name.is_empty() => {
                        if self.next().await? == b'\n' || older {
                            return Ok(());
                        }
                        let refused = ("Expected LF after headers", "HPE_LF_EXPECTED");
                        return Err(self.disagree(fields, refused));
                    }
                    b'\n' if name.is_empty() && older => return Ok(()),
                    b'\n' if name.is_empty() => return Err(self.disagree(fields, FIELD)),
                    b' ' if known(&name) => return Err(self.disagree(fields, FIELD)),
                    b':' if older || !name.is_empty() => break,
                    byte if token(byte) || (older && byte == b' ') => name.push(byte),
                    _ => return Err(self.disagree(fields, TOKEN)),
                }
                if fields.size + name.len() >= MAX_HEAD {
                    return Err(overflow(self.dialect));
                }
            }
            fields.size += name.len();
            let name = latin1(&name);
            let value = self.value(&name.to_ascii_lowercase(), fields).await?;
            headers.push(name, latin1(&value));
        }
    }

    /// One header's value with its line end, and what it means to the parser.
    async fn value(&mut self, name: &str, fields: &mut Fields) -> Result<Vec<u8>, Thrown> {
        const LENGTH: (&str, &str) = (
            "Invalid character in Content-Length",
            "HPE_INVALID_CONTENT_LENGTH",
        );
        const CHARACTER: (&str, &str) = ("Invalid header value char", "HPE_INVALID_HEADER_TOKEN");
        let older = self.dialect == Dialect::Undici6;
        let mut value = Vec::new();
        let is_length = name == "content-length";
        let mut spaced = false;
        loop {
            let byte = self.next().await?;
            match byte {
                b' ' | b'\t' if value.is_empty() => continue,
                b'\r' if value.is_empty() => {
                    if self.next().await? != b'\n' && !older {
                        let refused = ("Expected LF after CR", "HPE_LF_EXPECTED");
                        return Err(self.disagree(fields, refused));
                    }
                    if !matches!(self.peek().await?, b' ' | b'\t') {
                        if is_length {
                            let empty = ("Empty Content-Length", "HPE_INVALID_CONTENT_LENGTH");
                            return Err(self.disagree(fields, empty));
                        }
                        break;
                    }
                    if !older {
                        return Err(self.disagree(fields, CHARACTER));
                    }
                    // The older parser goes on to the next line.
                    continue;
                }
                b'\r' => {
                    if self.next().await? != b'\n' {
                        return Err(self.disagree(
                            fields,
                            ("Missing expected LF after header value", "HPE_LF_EXPECTED"),
                        ));
                    }
                    if !matches!(self.peek().await?, b' ' | b'\t') {
                        break;
                    }
                    if !older {
                        return Err(self.disagree(
                            fields,
                            (
                                "Unexpected whitespace after header value",
                                "HPE_INVALID_HEADER_TOKEN",
                            ),
                        ));
                    }
                    if is_length {
                        return Err(self.disagree(fields, LENGTH));
                    }
                    continue;
                }
                b'\n' if value.is_empty() || older => {
                    return Err(self.disagree(fields, CHARACTER));
                }
                b'\n' => {
                    return Err(self.disagree(
                        fields,
                        ("Missing expected CR after header value", "HPE_CR_EXPECTED"),
                    ));
                }
                _ => {}
            }
            if value.is_empty() {
                if is_length {
                    self.first_of_length(fields)?;
                }
                if name == "transfer-encoding" {
                    self.first_of_encoding(fields)?;
                }
            }
            if is_length {
                match byte {
                    b'0'..=b'9' if !spaced => {
                        let digit = u64::from(byte - b'0');
                        let so_far = fields.length.unwrap_or(0);
                        fields.length = so_far.checked_mul(10).and_then(|n| n.checked_add(digit));
                        if fields.length.is_none() {
                            let long = ("Content-Length overflow", "HPE_INVALID_CONTENT_LENGTH");
                            return Err(self.disagree(fields, long));
                        }
                    }
                    b' ' => spaced = true,
                    _ => return Err(self.disagree(fields, LENGTH)),
                }
                let counted = f64::from(byte) - f64::from(b'0');
                fields.stated = Some(fields.stated.unwrap_or(0.0) * 10.0 + counted);
            }
            if !visible(byte) {
                return Err(self.disagree(fields, CHARACTER));
            }
            value.push(byte);
            if fields.size + value.len() >= MAX_HEAD {
                return Err(overflow(self.dialect));
            }
        }
        fields.size += value.len();
        let said = latin1(&value);
        match name {
            "connection" | "proxy-connection" => {
                for word in said.split(',') {
                    match word.trim_matches(' ').to_ascii_lowercase().as_str() {
                        "close" => fields.close = true,
                        "keep-alive" => fields.persist = true,
                        "upgrade" => fields.connection_upgrade = true,
                        _ => {}
                    }
                }
            }
            "upgrade" => fields.upgrade = true,
            "transfer-encoding" if !value.is_empty() => {
                let last = said.rsplit(',').next().unwrap_or_default();
                fields.chunked = last.trim_matches(' ').eq_ignore_ascii_case("chunked");
            }
            _ => {}
        }
        Ok(value)
    }

    fn first_of_length(&self, fields: &Fields) -> Result<(), Thrown> {
        if fields.length.is_some() {
            let twice = ("Duplicate Content-Length", "HPE_UNEXPECTED_CONTENT_LENGTH");
            return Err(self.disagree(fields, twice));
        }
        if fields.encoded {
            return Err(self.disagree(
                fields,
                (
                    "Content-Length can't be present with Transfer-Encoding",
                    "HPE_INVALID_CONTENT_LENGTH",
                ),
            ));
        }
        Ok(())
    }

    fn first_of_encoding(&self, fields: &mut Fields) -> Result<(), Thrown> {
        if fields.length.is_some() {
            let both = (
                "Transfer-Encoding can't be present with Content-Length",
                "HPE_INVALID_TRANSFER_ENCODING",
            );
            return Err(self.disagree(fields, both));
        }
        fields.encoded = true;
        Ok(())
    }

    /// Whatever undici refuses once a length was read, it words as a body of another length.
    fn disagree(&self, fields: &Fields, otherwise: (&str, &str)) -> Thrown {
        let misfit = fields.stated.is_some_and(|stated| stated != fields.read);
        if self.dialect != Dialect::Node && misfit {
            return length_mismatch();
        }
        self.refuse(otherwise)
    }
}

/// The next response head.
pub(crate) async fn read_head(conn: &mut Conn, dialect: Dialect) -> Result<Head, Thrown> {
    let mut cursor = Cursor {
        conn,
        at: 0,
        dialect,
    };
    const VERSION: &str = "HPE_INVALID_VERSION";
    const STATUS: &str = "HPE_INVALID_STATUS";
    const PROTOCOL: (&str, &str) = ("Expected HTTP/, RTSP/ or ICE/", "HPE_INVALID_CONSTANT");
    while matches!(cursor.peek().await?, b'\r' | b'\n') {
        cursor.at += 1;
    }
    let protocol: &[u8] = match cursor.peek().await? {
        b'R' if dialect != Dialect::Undici6 => b"RTSP/",
        b'I' if dialect != Dialect::Undici6 => b"ICE/",
        _ => b"HTTP/",
    };
    for &byte in protocol {
        cursor.expect(byte, PROTOCOL).await?;
    }
    let major = cursor.next().await?;
    if !major.is_ascii_digit() {
        return Err(cursor.refuse(("Invalid major version", VERSION)));
    }
    cursor.expect(b'.', ("Expected dot", VERSION)).await?;
    let minor = cursor.next().await?;
    if !minor.is_ascii_digit() {
        return Err(cursor.refuse(("Invalid minor version", VERSION)));
    }
    if !matches!(
        (major, minor),
        (b'0', b'9') | (b'1', b'0' | b'1') | (b'2', b'0')
    ) {
        return Err(cursor.refuse(("Invalid HTTP version", VERSION)));
    }
    cursor
        .expect(b' ', ("Expected space after version", VERSION))
        .await?;
    let older = dialect == Dialect::Undici6;
    let mut status = 0.0;
    for at in 0.. {
        // Three digits; to the older parser, as many as make no more than 999.
        if at >= 3 && !(older && cursor.peek().await?.is_ascii_digit()) {
            break;
        }
        let digit = cursor.next().await?;
        if !digit.is_ascii_digit() {
            return Err(cursor.refuse(("Invalid status code", STATUS)));
        }
        status = status * 10.0 + f64::from(digit - b'0');
        if status > 999.0 {
            return Err(cursor.refuse(("Response overflow", STATUS)));
        }
    }
    match cursor.peek().await? {
        b' ' => cursor.at += 1,
        b'\r' => {}
        b'\n' if older => {}
        _ => return Err(cursor.refuse(("Invalid response status", STATUS))),
    }
    let mut reason = Vec::new();
    loop {
        match cursor.next().await? {
            b'\r' => {
                // A second `\r` passes for the `\n`.
                if cursor.peek().await? == b'\r' {
                    cursor.at += 1;
                } else {
                    let otherwise = ("Expected LF after CR", "HPE_LF_EXPECTED");
                    cursor.line_end(otherwise).await?;
                }
                break;
            }
            b'\n' if older => break,
            b'\n' => {
                let refused = ("Missing expected CR after response line", "HPE_CR_EXPECTED");
                return Err(cursor.refuse(refused));
            }
            byte => reason.push(byte),
        }
    }
    if cursor.peek().await? == b' ' {
        let refused = (
            "Unexpected space after start line",
            "HPE_INVALID_HEADER_TOKEN",
        );
        return Err(cursor.refuse(refused));
    }
    let (mut fields, mut headers) = (Fields::default(), Headers::new());
    cursor.fields(&mut fields, &mut headers).await?;
    cursor.done();
    fields.size = 0;
    let bodiless = status < 200.0 || status == 204.0 || status == 304.0;
    let endless = !bodiless && !fields.chunked && (fields.encoded || fields.length.is_none());
    let persistent = if (major, minor) == (b'1', b'1') {
        !fields.close
    } else {
        fields.persist
    };
    // The newer undici does not use a connection again that announced a body there cannot be.
    let unread = dialect == Dialect::Undici8
        && bodiless
        && (fields.encoded || fields.length.is_some_and(|n| n > 0));
    Ok(Head {
        status,
        reason: String::from_utf8_lossy(&reason).into_owned(),
        headers,
        keep_alive: persistent && !endless && !unread,
        upgrade: fields.upgrade && fields.connection_upgrade,
        dialect,
        fields,
    })
}

/// How much of the connection is this body.
#[derive(Clone)]
pub(crate) struct Framing {
    kind: Kind,
    dialect: Dialect,
    keep_alive: bool,
}

#[derive(Clone)]
enum Kind {
    Length {
        left: u64,
        /// The length undici added up is another.
        misread: bool,
    },
    Chunked {
        /// What is left of the chunk being read.
        left: u64,
        /// The bytes of body so far.
        read: f64,
    },
    UntilClose,
    Done,
}

impl Framing {
    pub(crate) fn of(head: &Head, method: &str) -> Self {
        let fields = &head.fields;
        let kind = if method == "HEAD" || head.status == 204.0 || head.status == 304.0 {
            Kind::Done
        } else if fields.chunked {
            Kind::Chunked { left: 0, read: 0.0 }
        } else {
            match fields.length.filter(|_| !fields.encoded) {
                None => Kind::UntilClose,
                Some(left) => {
                    let misread = head.dialect == Dialect::Undici8
                        && fields.stated.is_some_and(|stated| stated != left as f64);
                    if left == 0 && !misread {
                        Kind::Done
                    } else {
                        Kind::Length { left, misread }
                    }
                }
            }
        };
        Self {
            kind,
            dialect: head.dialect,
            keep_alive: head.keep_alive,
        }
    }

    pub(crate) fn done(&self) -> bool {
        matches!(self.kind, Kind::Done)
    }

    /// What is left of `conn` once the whole body is taken; `None` where some of it has yet
    /// to arrive.
    pub(crate) fn arrived(&self, conn: &Conn) -> Option<Vec<u8>> {
        // The other end of this one stays open and silent.
        let (silent, _open) = tokio::io::duplex(1);
        let mut copy = Conn::new(silent);
        copy.buffer.clone_from(&conn.buffer);
        let mut framing = self.clone();
        let mut whole = Box::pin(async {
            while framing.next(&mut copy).await?.is_some() {}
            Ok::<(), Thrown>(())
        });
        let mut context = Context::from_waker(Waker::noop());
        let complete = matches!(whole.as_mut().poll(&mut context), Poll::Ready(Ok(())));
        drop(whole);
        complete.then_some(copy.buffer)
    }

    /// The stream ended inside the body: a connection that was to close anyway is judged by
    /// the parser.
    fn cut(&self) -> Thrown {
        match self.kind {
            _ if self.keep_alive => other_side_closed(),
            Kind::Length { .. } => length_mismatch(),
            _ => parse_error(self.dialect, "Invalid EOF state", "HPE_INVALID_EOF_STATE"),
        }
    }

    /// Up to `limit` bytes of what is buffered or arrives next.
    async fn some(&self, conn: &mut Conn, limit: u64) -> Result<Vec<u8>, Thrown> {
        if conn.buffer.is_empty() && !conn.fill().await? {
            return Err(self.cut());
        }
        let limit = usize::try_from(limit).unwrap_or(usize::MAX);
        let take = conn.buffer.len().min(limit);
        Ok(conn.buffer.drain(..take).collect())
    }

    /// The parser's own steps, whose end of stream is [`Framing::cut`].
    fn at_end<T>(&self, stepped: Result<T, Thrown>) -> Result<T, Thrown> {
        stepped.map_err(|error| {
            if error == other_side_closed() {
                self.cut()
            } else {
                error
            }
        })
    }

    /// The next piece of the body; `None` at its end.
    pub(crate) async fn next(&mut self, conn: &mut Conn) -> Result<Option<Vec<u8>>, Thrown> {
        match self.kind {
            Kind::Done => Ok(None),
            Kind::Length { left, misread } => {
                if left == 0 {
                    return Err(length_mismatch());
                }
                let data = self.some(conn, left).await?;
                let left = left - data.len() as u64;
                self.kind = if left == 0 && !misread {
                    Kind::Done
                } else {
                    Kind::Length { left, misread }
                };
                Ok(Some(data))
            }
            Kind::UntilClose => {
                if conn.buffer.is_empty() && !conn.fill().await? {
                    self.kind = Kind::Done;
                    return Ok(None);
                }
                Ok(Some(std::mem::take(&mut conn.buffer)))
            }
            Kind::Chunked { mut left, mut read } => {
                if left == 0 {
                    let size = chunk_size(conn, self.dialect, read).await;
                    left = self.at_end(size)?;
                    if left == 0 {
                        self.kind = Kind::Done;
                        return Ok(None);
                    }
                }
                let data = self.some(conn, left).await?;
                left -= data.len() as u64;
                read += data.len() as f64;
                self.kind = Kind::Chunked { left, read };
                if left == 0 {
                    let ended = chunk_end(conn, self.dialect).await;
                    self.at_end(ended)?;
                }
                Ok(Some(data))
            }
        }
    }
}

/// The two bytes after a chunk's data.
async fn chunk_end(conn: &mut Conn, dialect: Dialect) -> Result<(), Thrown> {
    let mut cursor = Cursor {
        conn,
        at: 0,
        dialect,
    };
    let (first, second) = (cursor.next().await?, cursor.next().await);
    // The older parser takes any two.
    if dialect != Dialect::Undici6 {
        if first == b'\n' {
            let refused = ("Missing expected CR after chunk data", "HPE_CR_EXPECTED");
            return Err(cursor.refuse(refused));
        }
        let refused = ("Expected LF after chunk data", "HPE_STRICT");
        if first != b'\r' || second.clone()? != b'\n' {
            return Err(cursor.refuse(refused));
        }
    }
    second?;
    cursor.done();
    Ok(())
}

/// The line before a chunk, and after the last one the trailers.
async fn chunk_size(conn: &mut Conn, dialect: Dialect, read: f64) -> Result<u64, Thrown> {
    const SIZE: (&str, &str) = ("Invalid character in chunk size", "HPE_INVALID_CHUNK_SIZE");
    let mut cursor = Cursor {
        conn,
        at: 0,
        dialect,
    };
    let mut size: Option<u64> = None;
    loop {
        let byte = cursor.next().await?;
        if let Some(digit) = char::from(byte).to_digit(16) {
            let longer = size.unwrap_or(0).checked_mul(16);
            size = longer.map(|n| n + u64::from(digit));
            if size.is_none() {
                return Err(cursor.refuse(("Chunk size overflow", "HPE_INVALID_CHUNK_SIZE")));
            }
            continue;
        }
        match byte {
            _ if size.is_none() => return Err(cursor.refuse(SIZE)),
            b'\r' => {}
            b';' => extensions(&mut cursor).await?,
            b'\n' if dialect != Dialect::Undici6 => {
                let refused = ("Missing expected CR after chunk size", "HPE_CR_EXPECTED");
                return Err(cursor.refuse(refused));
            }
            _ => return Err(cursor.refuse(SIZE)),
        }
        break;
    }
    let otherwise = ("Expected LF after chunk size", "HPE_STRICT");
    cursor.line_end(otherwise).await?;
    let size = size.unwrap_or(0);
    if size == 0 {
        let mut fields = Fields {
            // The older parser has forgotten it, and reads a length here.
            encoded: dialect != Dialect::Undici6,
            read,
            ..Fields::default()
        };
        cursor.fields(&mut fields, &mut Headers::new()).await?;
        if fields.stated.is_some_and(|stated| stated != read) {
            return Err(length_mismatch());
        }
    }
    cursor.done();
    Ok(size)
}

/// `;name=value` after a chunk's size, up to and with the `\r`.
async fn extensions(cursor: &mut Cursor<'_>) -> Result<(), Thrown> {
    const STRICT: &str = "HPE_STRICT";
    const NO_CR: &str = "HPE_CR_EXPECTED";
    const VALUE_CR: (&str, &str) = ("Missing expected CR after chunk extension value", NO_CR);
    let older = cursor.dialect == Dialect::Undici6;
    'extension: loop {
        let mut started = false;
        loop {
            match cursor.next().await? {
                b' ' | b'\r' if !started => {
                    return Err(cursor.refuse(("Invalid character in chunk extensions", STRICT)));
                }
                byte if token(byte) => started = true,
                b'=' => break,
                b'\r' => return Ok(()),
                b';' => continue 'extension,
                b'\n' if !older => {
                    let refused = ("Missing expected CR after chunk extension name", NO_CR);
                    return Err(cursor.refuse(refused));
                }
                _ => {
                    let refused = ("Invalid character in chunk extensions name", STRICT);
                    return Err(cursor.refuse(refused));
                }
            }
        }
        let mut quoted_value = false;
        loop {
            match cursor.next().await? {
                b'"' if !quoted_value => {
                    quoted(cursor).await?;
                    quoted_value = true;
                }
                b'\r' => return Ok(()),
                b';' if quoted_value || !older => continue 'extension,
                // The older parser is back at the chunk's size.
                b';' => match cursor.next().await? {
                    b'\r' => return Ok(()),
                    b';' => continue 'extension,
                    _ => {
                        return Err(cursor.refuse((
                            "Invalid character in chunk size",
                            "HPE_INVALID_CHUNK_SIZE",
                        )));
                    }
                },
                b'\n' if !older => return Err(cursor.refuse(VALUE_CR)),
                _ if quoted_value => {
                    return Err(cursor
                        .refuse(("Invalid character in chunk extensions quote value", STRICT)));
                }
                byte if token(byte) => {}
                _ => {
                    let refused = ("Invalid character in chunk extensions value", STRICT);
                    return Err(cursor.refuse(refused));
                }
            }
        }
    }
}

async fn quoted(cursor: &mut Cursor<'_>) -> Result<(), Thrown> {
    loop {
        match cursor.next().await? {
            b'"' => return Ok(()),
            b'\\' if cursor.dialect != Dialect::Undici6 => {
                if !visible(cursor.next().await?) {
                    return Err(cursor.refuse((
                        "Invalid quoted-pair in chunk extensions quoted value",
                        "HPE_STRICT",
                    )));
                }
            }
            byte if visible(byte) && byte != b'\\' => {}
            _ => {
                return Err(cursor.refuse((
                    "Invalid character in chunk extensions quoted value",
                    "HPE_STRICT",
                )));
            }
        }
    }
}
