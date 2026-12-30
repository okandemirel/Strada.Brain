//! llhttp 9.5.0 for requests, with no leniency, and the limits Node 26.15.0 puts on it: a machine
//! that takes bytes as they come and fails at the byte that is wrong.

/// `maxHeaderSize`: the target, the names and the values of one head together.
const MAX_HEADER_SIZE: usize = 16 * 1024;
/// `kMaxChunkExtensionsSize`.
const MAX_CHUNK_EXTENSIONS: usize = 16 * 1024;
/// `maxHeaderPairs`, which counts names and values.
const MAX_HEADER_PAIRS: usize = 2000;

const METHODS: [&str; 47] = [
    "DELETE",
    "GET",
    "HEAD",
    "POST",
    "PUT",
    "CONNECT",
    "OPTIONS",
    "TRACE",
    "COPY",
    "LOCK",
    "MKCOL",
    "MOVE",
    "PROPFIND",
    "PROPPATCH",
    "SEARCH",
    "UNLOCK",
    "BIND",
    "REBIND",
    "UNBIND",
    "ACL",
    "REPORT",
    "MKACTIVITY",
    "CHECKOUT",
    "MERGE",
    "M-SEARCH",
    "NOTIFY",
    "SUBSCRIBE",
    "UNSUBSCRIBE",
    "PATCH",
    "PURGE",
    "MKCALENDAR",
    "LINK",
    "UNLINK",
    "SOURCE",
    "PRI",
    "DESCRIBE",
    "ANNOUNCE",
    "SETUP",
    "PLAY",
    "PAUSE",
    "TEARDOWN",
    "GET_PARAMETER",
    "SET_PARAMETER",
    "REDIRECT",
    "RECORD",
    "FLUSH",
    "QUERY",
];
/// The methods from `DESCRIBE` to `FLUSH`, which HTTP does not take.
const RTSP_ONLY: std::ops::Range<usize> = 35..46;

/// What a request is refused with: 400, 413 for chunk extensions and 431 for a head too large.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused(pub u16);

const BAD: Refused = Refused(400);

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Head {
    pub method: String,
    pub url: String,
    pub version: (u8, u8),
    /// Names in lower case, values as latin1.
    pub headers: Vec<(String, String)>,
    pub keep_alive: bool,
    pub upgrade: bool,
}

/// The parser's callbacks.
pub trait Sink {
    /// The first byte of a message.
    fn begin(&mut self);
    fn head(&mut self, head: Head);
    fn data(&mut self, bytes: &[u8]);
    fn complete(&mut self);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Url {
    Start,
    Schema,
    /// This many of the two slashes were read.
    SchemaDelim(u8),
    Server,
    ServerWithAt,
    Path,
    Query,
    Fragment,
}

/// Where a `Connection` value stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Token {
    /// Before a token, or inside one of the three words: which one, and how much of it.
    Word(usize, usize),
    Close,
    CloseSpace,
    Known,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Coding {
    /// This much of `chunked` was read.
    Chunked(usize),
    ChunkedLast,
    Other,
    Space,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    General,
    Connection(Token),
    Length { spaces: bool },
    Encoding(Coding),
    Upgrade,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Start,
    Method,
    MethodSpace,
    UrlSpaces,
    Url(Url),
    /// The line feed of a request line without a version.
    BareLf,
    ProtocolSpaces,
    Protocol,
    Slash,
    Major,
    Dot,
    Minor,
    LineCr,
    LineLf,
    Preface(usize),
    HeadersStart,
    FieldStart,
    Name,
    ValueSpaces,
    ValueSpacesLf,
    ValueEmpty,
    Value,
    ValueLf,
    ValueNext,
    HeadersLf,
    Body,
    ChunkSizeStart,
    ChunkSize,
    ExtensionStart,
    ExtensionName,
    ExtensionValue,
    ExtensionQuoted,
    ExtensionEscape,
    ExtensionQuotedDone,
    ChunkSizeLf,
    ChunkData,
    ChunkDataCr,
    ChunkDataLf,
    /// After a message that ends the connection.
    Closed,
    Failed,
}

#[derive(Clone, Copy, Debug, Default)]
struct Flags {
    keep_alive: bool,
    close: bool,
    connection_upgrade: bool,
    upgrade: bool,
    content_length: bool,
    transfer_encoding: bool,
    chunked: bool,
    trailing: bool,
}

#[derive(Debug)]
pub struct Parser {
    state: State,
    /// Inside a message: the stream may not end here.
    unsafe_to_end: bool,
    method: usize,
    /// The word being matched: the method or the protocol.
    word: Vec<u8>,
    url: Vec<u8>,
    major: u8,
    minor: u8,
    field: Field,
    name: Vec<u8>,
    value: Vec<u8>,
    headers: Vec<(String, String)>,
    pairs: usize,
    flags: Flags,
    length: u64,
    head_read: usize,
    /// The bytes of the open name, value or target that are not in `head_read` yet.
    span: usize,
    extensions_read: usize,
    extension_span: usize,
    upgrade: bool,
    /// The server has no `upgrade` listener, so `shouldUpgradeCallback` says no.
    ignores_upgrade: bool,
    /// The request asked for an upgrade nobody listens for: once it ends, the rest of the
    /// bytes it came with is dropped.
    drops_rest: bool,
    dropping: bool,
}

const WORDS: [(&[u8], Token); 3] = [
    (b"close", Token::Close),
    (b"upgrade", Token::Known),
    (b"keep-alive", Token::Known),
];

fn is_token(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

fn is_value(b: u8) -> bool {
    b == b'\t' || (b >= b' ' && b != 0x7f)
}

fn is_url(b: u8) -> bool {
    b.is_ascii_graphic() && !matches!(b, b'#' | b'?')
}

fn is_user_info(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"-_.!~*'()%;:&=+$,".contains(&b)
}

pub fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|b| char::from(*b)).collect()
}

/// The value without the spaces after it; those before it were never part of it.
fn trimmed(value: &[u8]) -> &[u8] {
    let end = value
        .iter()
        .rposition(|b| !matches!(b, b' ' | b'\t'))
        .map_or(0, |last| last + 1);
    value.get(..end).unwrap_or_default()
}

impl Default for Parser {
    fn default() -> Self {
        Self {
            state: State::Start,
            unsafe_to_end: false,
            method: 0,
            word: Vec::new(),
            url: Vec::new(),
            major: 0,
            minor: 0,
            field: Field::General,
            name: Vec::new(),
            value: Vec::new(),
            headers: Vec::new(),
            pairs: 0,
            flags: Flags::default(),
            length: 0,
            head_read: 0,
            span: 0,
            extensions_read: 0,
            extension_span: 0,
            upgrade: false,
            ignores_upgrade: false,
            drops_rest: false,
            dropping: false,
        }
    }
}

impl Parser {
    /// For a server without an `upgrade` listener: an upgrade request is read as any other.
    pub fn ignoring_upgrade(ignores_upgrade: bool) -> Self {
        Self {
            ignores_upgrade,
            ..Self::default()
        }
    }

    /// Reads `bytes`. `Some` is how many of them were taken when the rest is in the protocol
    /// the request asked for.
    pub fn execute(&mut self, bytes: &[u8], sink: &mut dyn Sink) -> Result<Option<usize>, Refused> {
        let result = self.read(bytes, sink);
        if result.is_err() {
            self.state = State::Failed;
        }
        result
    }

    /// The end of the stream.
    pub fn finish(&self) -> Result<(), Refused> {
        if self.unsafe_to_end && self.state != State::Failed {
            Err(BAD)
        } else {
            Ok(())
        }
    }

    fn read(&mut self, bytes: &[u8], sink: &mut dyn Sink) -> Result<Option<usize>, Refused> {
        let mut at = 0;
        while let Some(&byte) = bytes.get(at) {
            if let State::Body | State::ChunkData = self.state {
                let rest = bytes.get(at..).unwrap_or_default();
                let take = usize::try_from(self.length)
                    .unwrap_or(usize::MAX)
                    .min(rest.len());
                sink.data(rest.get(..take).unwrap_or_default());
                at += take;
                self.length -= take as u64;
                if self.length == 0 {
                    if self.state == State::ChunkData {
                        self.state = State::ChunkDataCr;
                    } else if self.message_done(sink) {
                        return Ok(Some(at));
                    }
                }
                continue;
            }
            // `false`: the next state looks at the same byte.
            if self.step(byte, sink)? {
                at += 1;
            }
            if self.upgrade && self.state == State::Closed {
                return Ok(Some(at));
            }
            if std::mem::take(&mut self.dropping) {
                break;
            }
        }
        self.close_span()?;
        self.close_extension()?;
        Ok(None)
    }

    /// `TrackHeader` at the end of a span, or of the bytes at hand.
    fn close_span(&mut self) -> Result<(), Refused> {
        self.head_read += std::mem::take(&mut self.span);
        if self.head_read >= MAX_HEADER_SIZE {
            return Err(Refused(431));
        }
        Ok(())
    }

    fn close_extension(&mut self) -> Result<(), Refused> {
        self.extensions_read += std::mem::take(&mut self.extension_span);
        if self.extensions_read > MAX_CHUNK_EXTENSIONS {
            return Err(Refused(413));
        }
        Ok(())
    }

    fn go(&mut self, state: State) -> bool {
        self.state = state;
        true
    }

    fn again(&mut self, state: State) -> bool {
        self.state = state;
        false
    }

    fn step(&mut self, b: u8, sink: &mut dyn Sink) -> Result<bool, Refused> {
        Ok(match self.state {
            State::Start => {
                if matches!(b, b'\r' | b'\n') {
                    return Ok(true);
                }
                self.unsafe_to_end = true;
                self.word.clear();
                self.url.clear();
                self.headers.clear();
                self.extensions_read = 0;
                sink.begin();
                self.again(State::Method)
            }
            State::Method => {
                self.word.push(b);
                if METHODS.iter().any(|m| m.as_bytes().starts_with(&self.word)) {
                    return Ok(true);
                }
                self.word.pop();
                self.method = METHODS
                    .iter()
                    .position(|m| m.as_bytes() == self.word)
                    .ok_or(BAD)?;
                self.again(State::MethodSpace)
            }
            State::MethodSpace if b == b' ' => self.go(State::UrlSpaces),
            State::UrlSpaces if b == b' ' => true,
            State::UrlSpaces => {
                let connect = self.method_name() == "CONNECT";
                self.again(State::Url(if connect { Url::Server } else { Url::Start }))
            }
            State::Url(state) => self.url_byte(state, b)?,
            State::BareLf if b == b'\n' => {
                (self.major, self.minor) = (0, 9);
                self.go(State::HeadersStart)
            }
            State::ProtocolSpaces if b == b' ' => true,
            State::ProtocolSpaces => {
                self.word.clear();
                self.again(State::Protocol)
            }
            State::Protocol => {
                self.word.push(b);
                let rtsp = RTSP_ONLY.contains(&self.method);
                let allowed = match self.word.as_slice() {
                    b"HTTP" => !rtsp,
                    b"RTSP" => rtsp || matches!(self.method_name(), "OPTIONS" | "GET" | "POST"),
                    b"ICE" => self.method_name() == "SOURCE",
                    part if [&b"HTTP"[..], b"RTSP", b"ICE"]
                        .iter()
                        .any(|p| p.starts_with(part)) =>
                    {
                        return Ok(true);
                    }
                    _ => false,
                };
                if !allowed {
                    return Err(BAD);
                }
                self.go(State::Slash)
            }
            State::Slash if b == b'/' => self.go(State::Major),
            State::Major if b.is_ascii_digit() => {
                self.major = b - b'0';
                self.go(State::Dot)
            }
            State::Dot if b == b'.' => self.go(State::Minor),
            State::Minor if b.is_ascii_digit() => {
                self.minor = b - b'0';
                if !matches!((self.major, self.minor), (0, 9) | (1, 0 | 1) | (2, 0)) {
                    return Err(BAD);
                }
                self.go(if self.method_name() == "PRI" {
                    State::Preface(0)
                } else {
                    State::LineCr
                })
            }
            State::Preface(read) => {
                const PREFACE: &[u8] = b"\r\n\r\nSM\r\n\r\n";
                // The whole of it is refused too.
                if PREFACE.get(read) != Some(&b) || read + 1 == PREFACE.len() {
                    return Err(BAD);
                }
                self.go(State::Preface(read + 1))
            }
            State::LineCr if b == b'\r' => self.go(State::LineLf),
            State::LineLf if b == b'\n' => self.go(State::HeadersStart),
            State::HeadersStart if b != b' ' => self.again(State::FieldStart),
            State::FieldStart => match b {
                b'\r' => self.go(State::HeadersLf),
                b if is_token(b) => {
                    self.pairs += 2;
                    self.name.clear();
                    self.again(State::Name)
                }
                _ => return Err(BAD),
            },
            State::Name if is_token(b) => {
                self.name.push(b.to_ascii_lowercase());
                self.span += 1;
                true
            }
            State::Name if b == b':' => {
                self.close_span()?;
                if self.pairs > MAX_HEADER_PAIRS {
                    return Err(Refused(431));
                }
                self.field = match self.name.as_slice() {
                    b"connection" | b"proxy-connection" => Field::Connection(Token::Word(0, 0)),
                    b"content-length" if self.flags.transfer_encoding => return Err(BAD),
                    b"content-length" => Field::Length { spaces: false },
                    b"transfer-encoding" if self.flags.content_length => return Err(BAD),
                    b"transfer-encoding" => Field::Encoding(Coding::Chunked(0)),
                    b"upgrade" => Field::Upgrade,
                    _ => Field::General,
                };
                self.value.clear();
                self.go(State::ValueSpaces)
            }
            State::ValueSpaces => match b {
                b' ' | b'\t' => true,
                b'\r' => self.go(State::ValueSpacesLf),
                b'\n' => return Err(BAD),
                _ => {
                    self.value_starts()?;
                    self.again(State::Value)
                }
            },
            State::ValueSpacesLf if b == b'\n' => self.go(State::ValueEmpty),
            State::ValueEmpty => {
                if matches!(b, b' ' | b'\t')
                    || matches!(self.field, Field::Length { .. } | Field::Encoding(_))
                {
                    return Err(BAD);
                }
                self.header_done();
                self.again(State::FieldStart)
            }
            State::Value => {
                if b == b'\r' {
                    self.close_span()?;
                    self.value_ends();
                    return Ok(self.go(State::ValueLf));
                }
                if !is_value(b) || self.value_byte(b).is_err() {
                    self.close_span()?;
                    return Err(BAD);
                }
                self.value.push(b);
                self.span += 1;
                true
            }
            State::ValueLf if b == b'\n' => self.go(State::ValueNext),
            State::ValueNext if !matches!(b, b' ' | b'\t') => {
                self.header_done();
                self.again(State::FieldStart)
            }
            State::HeadersLf if b == b'\n' => {
                self.state = State::Closed;
                if self.flags.trailing {
                    self.head_read = 0;
                    self.message_done(sink);
                } else {
                    self.headers_done(sink)?;
                }
                true
            }
            State::ChunkSizeStart | State::ChunkSize => match char::from(b).to_digit(16) {
                Some(digit) => {
                    self.length = self
                        .length
                        .checked_mul(16)
                        .and_then(|n| n.checked_add(u64::from(digit)))
                        .ok_or(BAD)?;
                    self.go(State::ChunkSize)
                }
                None if self.state == State::ChunkSizeStart => return Err(BAD),
                None => match b {
                    b'\r' => self.go(State::ChunkSizeLf),
                    b';' => self.go(State::ExtensionStart),
                    _ => return Err(BAD),
                },
            },
            State::ExtensionStart if !matches!(b, b' ' | b'\r') => self.again(State::ExtensionName),
            State::ExtensionName | State::ExtensionValue if is_token(b) => {
                self.extension_span += 1;
                true
            }
            State::ExtensionName | State::ExtensionValue => {
                if self.state == State::ExtensionValue && b == b'"' {
                    self.extension_span += 1;
                    return Ok(self.go(State::ExtensionQuoted));
                }
                self.close_extension()?;
                match b {
                    b'=' if self.state == State::ExtensionName => self.go(State::ExtensionValue),
                    b';' => self.go(State::ExtensionStart),
                    b'\r' => self.go(State::ChunkSizeLf),
                    _ => return Err(BAD),
                }
            }
            State::ExtensionQuoted | State::ExtensionEscape => {
                self.extension_span += 1;
                if !is_value(b) {
                    self.close_extension()?;
                    return Err(BAD);
                }
                match (self.state, b) {
                    (State::ExtensionQuoted, b'"') => {
                        self.close_extension()?;
                        self.go(State::ExtensionQuotedDone)
                    }
                    (State::ExtensionQuoted, b'\\') => self.go(State::ExtensionEscape),
                    _ => self.go(State::ExtensionQuoted),
                }
            }
            State::ExtensionQuotedDone if b == b';' => self.go(State::ExtensionStart),
            State::ExtensionQuotedDone if b == b'\r' => self.go(State::ChunkSizeLf),
            State::ChunkSizeLf if b == b'\n' => {
                self.head_read = 0;
                self.extensions_read = 0;
                if self.length == 0 {
                    self.flags.trailing = true;
                    self.go(State::FieldStart)
                } else {
                    self.go(State::ChunkData)
                }
            }
            State::ChunkDataCr if b == b'\r' => self.go(State::ChunkDataLf),
            State::ChunkDataLf if b == b'\n' => {
                self.head_read = 0;
                self.length = 0;
                self.go(State::ChunkSizeStart)
            }
            State::Closed if matches!(b, b'\r' | b'\n') => true,
            _ => return Err(BAD),
        })
    }

    fn method_name(&self) -> &'static str {
        METHODS.get(self.method).copied().unwrap_or_default()
    }

    fn url_byte(&mut self, state: Url, b: u8) -> Result<bool, Refused> {
        let ends = !matches!(state, Url::Start | Url::Schema | Url::SchemaDelim(_));
        if ends && matches!(b, b' ' | b'\r' | b'\n') {
            self.close_span()?;
            return match b {
                b' ' => Ok(self.go(State::ProtocolSpaces)),
                b'\r' => Ok(self.go(State::BareLf)),
                _ => Err(BAD),
            };
        }
        let next = match (state, b) {
            (Url::Start, b'/' | b'*') => Url::Path,
            (Url::Start | Url::Schema, b) if b.is_ascii_alphabetic() => Url::Schema,
            (Url::Schema, b':') => Url::SchemaDelim(0),
            (Url::SchemaDelim(0), b'/') => Url::SchemaDelim(1),
            (Url::SchemaDelim(_), b'/') => Url::Server,
            (Url::Server | Url::ServerWithAt, b'/') => Url::Path,
            (Url::Server | Url::ServerWithAt | Url::Path, b'?') => Url::Query,
            (Url::Server, b'@') => Url::ServerWithAt,
            (Url::Server | Url::ServerWithAt, b) if is_user_info(b) || matches!(b, b'[' | b']') => {
                Url::Server
            }
            (Url::Path | Url::Query, b'#') => Url::Fragment,
            (Url::Path, b) if is_url(b) => Url::Path,
            (Url::Query, b) if is_url(b) || b == b'?' => Url::Query,
            (Url::Fragment, b) if is_url(b) || matches!(b, b'?' | b'#') => Url::Fragment,
            _ => return Err(BAD),
        };
        self.url.push(b);
        self.span += 1;
        Ok(self.go(State::Url(next)))
    }

    fn value_starts(&mut self) -> Result<(), Refused> {
        match self.field {
            Field::Upgrade => self.flags.upgrade = true,
            Field::Encoding(_) if self.flags.chunked => return Err(BAD),
            Field::Encoding(_) => self.flags.transfer_encoding = true,
            Field::Length { .. } if self.flags.content_length => return Err(BAD),
            _ => {}
        }
        Ok(())
    }

    fn value_byte(&mut self, b: u8) -> Result<(), Refused> {
        match self.field {
            Field::General | Field::Upgrade => {}
            Field::Length { spaces } => {
                if matches!(b, b' ' | b'\t') {
                    self.field = Field::Length { spaces: true };
                } else if b.is_ascii_digit() && !spaces {
                    self.length = self
                        .length
                        .checked_mul(10)
                        .and_then(|n| n.checked_add(u64::from(b - b'0')))
                        .ok_or(BAD)?;
                } else {
                    return Err(BAD);
                }
            }
            Field::Encoding(coding) => {
                const CHUNKED: &[u8] = b"chunked";
                let space = matches!(b, b' ' | b'\t');
                self.field = Field::Encoding(match coding {
                    Coding::Space if space => Coding::Space,
                    Coding::Space | Coding::Chunked(_) => {
                        let read = match coding {
                            Coding::Chunked(read) => read,
                            _ => 0,
                        };
                        if CHUNKED.get(read) == Some(&b.to_ascii_lowercase()) {
                            if read + 1 == CHUNKED.len() {
                                Coding::ChunkedLast
                            } else {
                                Coding::Chunked(read + 1)
                            }
                        } else if b == b',' {
                            Coding::Space
                        } else {
                            Coding::Other
                        }
                    }
                    Coding::ChunkedLast if space => Coding::ChunkedLast,
                    // Nothing may follow `chunked`.
                    Coding::ChunkedLast if b == b',' => return Err(BAD),
                    Coding::Other if b == b',' => Coding::Space,
                    Coding::ChunkedLast | Coding::Other => Coding::Other,
                });
            }
            Field::Connection(token) => self.field = Field::Connection(self.connection(token, b)),
        }
        Ok(())
    }

    fn connection(&mut self, token: Token, b: u8) -> Token {
        let space = matches!(b, b' ' | b'\t');
        match token {
            Token::Word(_, 0) if space => token,
            Token::Word(word, read) => {
                let lower = b.to_ascii_lowercase();
                let found = WORDS.iter().enumerate().find(|(index, (text, _))| {
                    (read == 0 || *index == word) && text.get(read) == Some(&lower)
                });
                match found {
                    Some((_, (text, known))) if read + 1 == text.len() => {
                        // Which word it was is kept until the comma or the end.
                        self.value_word(text);
                        *known
                    }
                    Some((index, _)) => Token::Word(index, read + 1),
                    None if b == b',' => Token::Word(0, 0),
                    None => Token::Other,
                }
            }
            Token::Close | Token::CloseSpace | Token::Known if b == b',' => {
                self.connection_flag();
                Token::Word(0, 0)
            }
            Token::Close | Token::CloseSpace if space => Token::CloseSpace,
            Token::Known if space => Token::Known,
            // `close` stands once a space follows it, whatever comes then.
            Token::CloseSpace => {
                self.connection_flag();
                Token::Other
            }
            Token::Other if b == b',' => Token::Word(0, 0),
            Token::Close | Token::Known | Token::Other => Token::Other,
        }
    }

    fn value_word(&mut self, word: &[u8]) {
        self.word.clear();
        self.word.extend_from_slice(word);
    }

    fn connection_flag(&mut self) {
        match self.word.as_slice() {
            b"close" => self.flags.close = true,
            b"upgrade" => self.flags.connection_upgrade = true,
            b"keep-alive" => self.flags.keep_alive = true,
            _ => {}
        }
    }

    fn value_ends(&mut self) {
        if matches!(self.field, Field::Length { .. }) {
            self.flags.content_length = true;
        }
    }

    fn header_done(&mut self) {
        match self.field {
            Field::Connection(Token::Close | Token::CloseSpace | Token::Known) => {
                self.connection_flag();
            }
            Field::Encoding(Coding::ChunkedLast) => self.flags.chunked = true,
            _ => {}
        }
        // Trailers are not read by anyone.
        if !self.flags.trailing {
            self.headers
                .push((latin1(&self.name), latin1(trimmed(&self.value))));
        }
    }

    fn keeps_alive(&self) -> bool {
        if self.major > 0 && self.minor > 0 {
            !self.flags.close
        } else {
            self.flags.keep_alive
        }
    }

    fn headers_done(&mut self, sink: &mut dyn Sink) -> Result<(), Refused> {
        self.head_read = 0;
        self.pairs = 0;
        let connect = self.method_name() == "CONNECT";
        let asked = self.flags.upgrade && self.flags.connection_upgrade;
        self.upgrade = connect || (!self.ignores_upgrade && asked);
        self.drops_rest = !connect && self.ignores_upgrade && asked;
        sink.head(Head {
            method: self.method_name().to_owned(),
            url: latin1(&self.url),
            version: (self.major, self.minor),
            headers: std::mem::take(&mut self.headers),
            keep_alive: self.keeps_alive(),
            upgrade: self.upgrade,
        });
        if connect {
            self.message_done(sink);
        } else if self.flags.chunked {
            self.length = 0;
            self.state = State::ChunkSizeStart;
        } else if self.flags.transfer_encoding {
            return Err(BAD);
        } else if self.length > 0 {
            self.state = State::Body;
        } else {
            self.message_done(sink);
        }
        Ok(())
    }

    /// `true` when what follows is in another protocol.
    fn message_done(&mut self, sink: &mut dyn Sink) -> bool {
        sink.complete();
        self.unsafe_to_end = false;
        self.pairs = 0;
        self.length = 0;
        self.state = if self.keeps_alive() && !self.upgrade {
            State::Start
        } else {
            State::Closed
        };
        self.flags = Flags::default();
        self.dropping = std::mem::take(&mut self.drops_rest);
        self.upgrade
    }
}

#[cfg(test)]
// Test code may unwrap.
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Seen {
        begun: usize,
        heads: Vec<Head>,
        body: Vec<u8>,
        completed: usize,
    }

    impl Sink for Seen {
        fn begin(&mut self) {
            self.begun += 1;
        }
        fn head(&mut self, head: Head) {
            self.heads.push(head);
        }
        fn data(&mut self, bytes: &[u8]) {
            self.body.extend_from_slice(bytes);
        }
        fn complete(&mut self) {
            self.completed += 1;
        }
    }

    type Outcome = (Seen, Result<Option<usize>, Refused>, Result<(), Refused>);

    /// Whole, and one byte at a time, which must come to the same.
    fn parse(input: &str) -> Outcome {
        let bytes: Vec<u8> = input.chars().map(|c| c as u8).collect();
        let (mut whole, mut parser) = (Seen::default(), Parser::default());
        let result = parser.execute(&bytes, &mut whole);
        let end = parser.finish();

        let (mut cut, mut parser) = (Seen::default(), Parser::default());
        let mut cut_result = Ok(None);
        for (at, byte) in bytes.iter().enumerate() {
            cut_result = parser
                .execute(&[*byte], &mut cut)
                .map(|taken| taken.map(|n| at + n));
            if cut_result != Ok(None) {
                break;
            }
        }
        assert_eq!(cut_result, result, "{input:?}");
        assert_eq!(cut.heads, whole.heads, "{input:?}");
        assert_eq!(cut.body, whole.body, "{input:?}");
        assert_eq!(cut.completed, whole.completed, "{input:?}");
        (whole, result, end)
    }

    #[test]
    fn takes_request_lines_as_llhttp_does() {
        for (line, version) in [
            ("GET /h HTTP/1.1", (1, 1)),
            ("GET   /h   HTTP/1.1", (1, 1)),
            ("GET /h HTTP/2.0", (2, 0)),
            ("GET /h", (0, 9)),
            ("GET http://u@h/x?y#z HTTP/1.0", (1, 0)),
            ("SOURCE /h ICE/1.0", (1, 0)),
            ("GET /h RTSP/1.0", (1, 0)),
        ] {
            let (seen, result, end) = parse(&format!("\r\n{line}\r\n\r\n"));
            assert_eq!((result, end), (Ok(None), Ok(())), "{line}");
            assert_eq!(seen.heads.first().unwrap().version, version, "{line}");
        }
        for line in [
            "GET h HTTP/1.1",
            "GET ?h HTTP/1.1",
            "GET /\u{e9} HTTP/1.1",
            "GET /h HTTP/1.1 ",
            "GET /h HTTP/1.2",
            "GET /h ICE/1.0",
            "GET /h\tHTTP/1.1",
            "get /h HTTP/1.1",
            " GET /h HTTP/1.1",
            "PRI * HTTP/2.0",
        ] {
            let (seen, result, _) = parse(&format!("{line}\r\n\r\n"));
            let _ = seen.begun;
            if line.starts_with("PRI") {
                // The preface is refused at its last byte or the first wrong one.
                assert_eq!(result, Ok(None), "{line}");
                let (_, result, _) = parse(&format!("{line}\r\n\r\nSM\r\n\r\n"));
                assert_eq!(result, Err(BAD), "{line}");
            } else {
                assert_eq!(result, Err(BAD), "{line}");
            }
        }
        assert_eq!(parse("GET /h HTTP/1.1\nA: b\r\n\r\n").1, Err(BAD));
    }

    #[test]
    fn frames_bodies_and_refuses_what_is_ambiguous() {
        const LINE: &str = "POST /h HTTP/1.1\r\n";
        let (seen, result, end) = parse(&format!(
            "{LINE}Content-Length: 3 \r\n\r\nabc{LINE}Transfer-Encoding: x, chunked\r\n\r\n\
             2;a=\"b;\";c\r\nde\r\n0\r\nT: 1\r\n\r\n"
        ));
        assert_eq!((result, end), (Ok(None), Ok(())));
        assert_eq!((seen.body.as_slice(), seen.completed), (&b"abcde"[..], 2));

        for head in [
            "Content-Length: 1\r\nContent-Length: 1",
            "Content-Length:",
            "Content-Length: 1 1",
            "Content-Length: 18446744073709551616",
            "Content-Length: 1\r\nTransfer-Encoding: chunked",
            "Transfer-Encoding: chunked\r\nContent-Length: 1",
            "Transfer-Encoding: chunked, x",
            "A: b\r\n c",
            "A : b",
            "A: \u{1}",
        ] {
            let (seen, result, _) = parse(&format!("{LINE}{head}\r\n\r\n"));
            assert_eq!(result, Err(BAD), "{head}");
            assert!(seen.heads.is_empty(), "{head}");
        }
        // The head is handed over before the coding is refused.
        let (seen, result, _) = parse(&format!("{LINE}Transfer-Encoding: gzip\r\n\r\n"));
        assert_eq!((seen.heads.len(), result), (1, Err(BAD)));

        for body in ["zz", "\r\n", "2 \r\n", "2\n", "2\r\nabc", "2; a\r\n"] {
            let head = "Transfer-Encoding: chunked\r\n\r\n";
            assert_eq!(parse(&format!("{LINE}{head}{body}")).1, Err(BAD), "{body}");
        }
    }

    #[test]
    fn holds_nodes_limits() {
        let size = |n: usize| format!("GET / HTTP/1.1\r\nX: {}\r\n\r\n", "a".repeat(n));
        assert_eq!(parse(&size(16_381)).1, Ok(None));
        assert_eq!(parse(&size(16_382)).1, Err(Refused(431)));
        let count = |n: usize| format!("GET / HTTP/1.1\r\n{}\r\n", "A:\r\n".repeat(n));
        assert_eq!(parse(&count(1000)).1, Ok(None));
        assert_eq!(parse(&count(1001)).1, Err(Refused(431)));
        let extension = |n: usize| {
            let extension = "a".repeat(n);
            format!("POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n1;{extension}\r\n")
        };
        assert_eq!(parse(&extension(16_384)).1, Ok(None));
        assert_eq!(parse(&extension(16_385)).1, Err(Refused(413)));
    }

    #[test]
    fn says_what_becomes_of_the_connection() {
        for (version, connection, kept) in [
            ("1.1", "x", true),
            ("1.1", "close", false),
            ("1.1", "keep-alive, close", false),
            ("1.1", "closex", true),
            ("1.1", "close x", false),
            ("1.0", "x", false),
            ("1.0", "Keep-Alive", true),
        ] {
            for name in ["Connection", "Proxy-Connection"] {
                let input = format!("GET / HTTP/{version}\r\n{name}: {connection}\r\n\r\n");
                let (seen, _, _) = parse(&input);
                assert_eq!(seen.heads.first().unwrap().keep_alive, kept, "{input:?}");
                // What follows the last message is refused, but for line ends.
                assert_eq!(parse(&format!("{input}\r\n")).1, Ok(None));
                let next = parse(&format!("{input}GET / HTTP/1.1\r\n\r\n")).1;
                assert_eq!(next, if kept { Ok(None) } else { Err(BAD) }, "{input:?}");
            }
        }
        let upgrade = "GET / HTTP/1.1\r\nConnection: a, Upgrade\r\nUpgrade: b\r\n\r\n";
        assert_eq!(
            parse(&format!("{upgrade}rest")).1,
            Ok(Some(Vec::from(upgrade).len()))
        );
        let empty = upgrade.replace(": b", ":");
        assert!(!parse(&empty).0.heads.first().unwrap().upgrade);
        assert_eq!(parse("CONNECT h:1 HTTP/1.1\r\n\r\nrest").1, Ok(Some(24)));
    }

    #[test]
    fn may_only_end_between_messages() {
        for (input, whole) in [
            ("", true),
            ("\r\n", true),
            ("GET /", false),
            ("GET / HTTP/1.1\r\n\r\n", true),
            ("POST / HTTP/1.1\r\nContent-Length: 2\r\n\r\na", false),
        ] {
            assert_eq!(parse(input).2.is_ok(), whole, "{input:?}");
        }
    }
}
