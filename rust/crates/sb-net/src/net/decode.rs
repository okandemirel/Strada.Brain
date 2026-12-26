//! `content-encoding`, undone as Node's zlib streams do it for undici.

use brotli_decompressor::{BrotliDecompressStream, BrotliResult, BrotliState, StandardAlloc};
use flate2::Crc;
use sb_js::json::Value;
use zlib_rs::{Inflate, InflateFlush, Status};
use zstd::stream::raw::{DParameter, InBuffer, Operation, OutBuffer};

use crate::net::thrown::{ErrorInfo, Thrown};

/// What a decoder's `error` event carries.
struct Broken {
    message: String,
    code: String,
    errno: f64,
}

type Out = Result<(), Broken>;

fn data_error(message: &str) -> Broken {
    Broken {
        message: message.to_owned(),
        code: "Z_DATA_ERROR".to_owned(),
        errno: -3.0,
    }
}

const PIECE: usize = 32 * 1024;

type Allocator = StandardAlloc;

enum Coding {
    Gzip(Box<Gzip>),
    /// Zlib or raw, told by the first byte.
    Deflate(Option<Box<Zlib>>),
    Brotli {
        state: Box<BrotliState<Allocator, Allocator, Allocator>>,
        ended: bool,
    },
    Zstd(Zstd),
}

/// A raw deflate stream over the full window.
fn new_inflate() -> Inflate {
    Inflate::new(false, 15)
}

/// Runs the deflate stream over `input`, takes what it used and says whether it ended.
fn inflate(raw: &mut Inflate, input: &mut &[u8], out: &mut Vec<u8>) -> Result<bool, Broken> {
    loop {
        let (read, written) = (raw.total_in(), raw.total_out());
        let mut piece = vec![0; PIECE];
        let status = raw
            .decompress(input, &mut piece, InflateFlush::SyncFlush)
            .map_err(|_| data_error(raw.error_message().unwrap_or("invalid block type")))?;
        let used = usize::try_from(raw.total_in() - read).unwrap_or_default();
        let made = usize::try_from(raw.total_out() - written).unwrap_or_default();
        *input = input.get(used..).unwrap_or_default();
        out.extend(piece.into_iter().take(made));
        if status == Status::StreamEnd {
            return Ok(true);
        }
        if used == 0 && made == 0 {
            return Ok(false);
        }
    }
}

/// Where a gzip stream is: bytes of a header or a trailer are kept until they are enough.
enum GzipAt {
    Header(Vec<u8>),
    Data,
    Trailer(Vec<u8>),
    /// After a member: another one, or a zero byte and nothing more.
    Between,
    Over,
}

struct Gzip {
    at: GzipAt,
    raw: Inflate,
    check: Crc,
}

/// The length of the gzip header these bytes begin with, or `None` for one still cut.
fn gzip_header(bytes: &[u8]) -> Result<Option<usize>, Broken> {
    let Some(&[first, second]) = bytes.get(..2) else {
        return Ok(None);
    };
    if [first, second] != [0x1f, 0x8b] {
        return Err(data_error("incorrect header check"));
    }
    let Some(&[method, flags]) = bytes.get(2..4) else {
        return Ok(None);
    };
    if method != 8 {
        return Err(data_error("unknown compression method"));
    }
    if flags & 0xe0 != 0 {
        return Err(data_error("unknown header flags set"));
    }
    let mut at = 10;
    if flags & 4 != 0 {
        let Some(&[low, high]) = bytes.get(at..at + 2) else {
            return Ok(None);
        };
        at += 2 + usize::from(u16::from_le_bytes([low, high]));
    }
    for flag in [8, 16] {
        if flags & flag != 0 {
            let rest = bytes.get(at..).unwrap_or_default();
            let Some(end) = rest.iter().position(|&b| b == 0) else {
                return Ok(None);
            };
            at += end + 1;
        }
    }
    if flags & 2 != 0 {
        let Some(&[low, high]) = bytes.get(at..at + 2) else {
            return Ok(None);
        };
        let mut check = Crc::new();
        check.update(bytes.get(..at).unwrap_or_default());
        if check.sum() & 0xffff != u32::from(u16::from_le_bytes([low, high])) {
            return Err(data_error("header crc mismatch"));
        }
        at += 2;
    }
    Ok(bytes.get(..at).map(|_| at))
}

impl Gzip {
    fn new() -> Self {
        Self {
            at: GzipAt::Header(Vec::new()),
            raw: new_inflate(),
            check: Crc::new(),
        }
    }

    fn push(&mut self, mut input: &[u8], out: &mut Vec<u8>) -> Out {
        loop {
            match &mut self.at {
                GzipAt::Header(held) => {
                    let before = held.len();
                    held.extend_from_slice(input);
                    let Some(end) = gzip_header(held)? else {
                        return Ok(());
                    };
                    input = input.get(end - before..).unwrap_or_default();
                    self.raw = new_inflate();
                    self.check = Crc::new();
                    self.at = GzipAt::Data;
                }
                GzipAt::Data => {
                    let mut made = Vec::new();
                    let ended = inflate(&mut self.raw, &mut input, &mut made);
                    self.check.update(&made);
                    out.append(&mut made);
                    if !ended? {
                        return Ok(());
                    }
                    self.at = GzipAt::Trailer(Vec::new());
                }
                GzipAt::Trailer(held) => {
                    let missing = 8 - held.len();
                    held.extend(input.iter().take(missing));
                    input = input.get(missing..).unwrap_or_default();
                    let sum = held.get(..4);
                    if sum.is_some_and(|sum| sum != self.check.sum().to_le_bytes()) {
                        return Err(data_error("incorrect data check"));
                    }
                    let Some(length) = held.get(4..8) else {
                        return Ok(());
                    };
                    if length != self.check.amount().to_le_bytes() {
                        return Err(data_error("incorrect length check"));
                    }
                    self.at = GzipAt::Between;
                }
                GzipAt::Between => match input.first() {
                    None => return Ok(()),
                    Some(0) => self.at = GzipAt::Over,
                    Some(_) => self.at = GzipAt::Header(Vec::new()),
                },
                GzipAt::Over => return Ok(()),
            }
        }
    }
}

/// `deflate`: a zlib stream, or a raw one. What follows its end is ignored.
struct Zlib {
    /// The two bytes of the header, `None` once read and for a raw stream.
    header: Option<Vec<u8>>,
    raw: Inflate,
    /// The Adler-32 of a zlib stream.
    sum: Option<(u32, u32)>,
    trailer: Vec<u8>,
    ended: bool,
}

impl Zlib {
    fn new(first: u8) -> Self {
        let zlib = first & 0x0f == 0x08;
        Self {
            header: zlib.then(Vec::new),
            raw: new_inflate(),
            sum: zlib.then_some((1, 0)),
            trailer: Vec::new(),
            ended: false,
        }
    }

    fn push(&mut self, mut input: &[u8], out: &mut Vec<u8>) -> Out {
        if let Some(held) = &mut self.header {
            let missing = 2 - held.len();
            held.extend(input.iter().take(missing));
            input = input.get(missing..).unwrap_or_default();
            let Some(&[first, second]) = held.get(..2) else {
                return Ok(());
            };
            if u16::from_be_bytes([first, second]) % 31 != 0 {
                return Err(data_error("incorrect header check"));
            }
            if first >> 4 > 7 {
                return Err(data_error("invalid window size"));
            }
            if second & 0x20 != 0 {
                return Err(Broken {
                    message: "Missing dictionary".to_owned(),
                    code: "Z_NEED_DICT".to_owned(),
                    errno: 2.0,
                });
            }
            self.header = None;
        }
        if !self.ended {
            let mut made = Vec::new();
            let ended = inflate(&mut self.raw, &mut input, &mut made);
            if let Some((a, b)) = &mut self.sum {
                for byte in &made {
                    *a = (*a + u32::from(*byte)) % 65521;
                    *b = (*b + *a) % 65521;
                }
            }
            out.append(&mut made);
            self.ended = ended?;
        }
        if let (true, Some((a, b))) = (self.ended, self.sum) {
            let missing = 4 - self.trailer.len();
            self.trailer.extend(input.iter().take(missing));
            let sum = self.trailer.get(..4);
            if sum.is_some_and(|sum| sum != (b << 16 | a).to_be_bytes()) {
                return Err(data_error("incorrect data check"));
            }
        }
        Ok(())
    }
}

struct Zstd {
    raw: zstd::stream::raw::Decoder<'static>,
    /// Between frames; a stream that ends elsewhere, or before the first, is cut.
    complete: bool,
    over: bool,
}

/// Node's code for libzstd's words.
fn zstd_broken(error: &std::io::Error) -> Broken {
    let message = error.to_string();
    let (code, errno) = match message.as_str() {
        "Unknown frame descriptor" => ("prefix_unknown", 10.0),
        "Version not supported" => ("version_unsupported", 12.0),
        "Unsupported frame parameter" => ("frameParameter_unsupported", 14.0),
        "Frame requires too much memory for decoding" => ("frameParameter_windowTooLarge", 16.0),
        "Restored data doesn't match checksum" => ("checksum_wrong", 22.0),
        "Dictionary mismatch" => ("dictionary_wrong", 32.0),
        _ => ("corruption_detected", 20.0),
    };
    Broken {
        message,
        code: format!("ZSTD_error_{code}"),
        errno,
    }
}

/// Whether these bytes begin a zstd frame, or one to be skipped.
fn zstd_frame(bytes: &[u8]) -> bool {
    matches!(
        bytes,
        [0x28, 0xb5, 0x2f, 0xfd, ..] | [0x50..=0x5f, 0x2a, 0x4d, 0x18, ..]
    )
}

impl Zstd {
    fn push(&mut self, chunk: &[u8], out: &mut Vec<u8>) -> Out {
        let mut input = InBuffer::around(chunk);
        while !self.over {
            let rest = chunk.get(input.pos()..).unwrap_or_default();
            if rest.is_empty() {
                break;
            }
            if self.complete && !zstd_frame(rest) {
                self.over = true;
                break;
            }
            self.complete = false;
            loop {
                let mut piece = vec![0; PIECE];
                let mut output = OutBuffer::around(piece.as_mut_slice());
                let hint = self
                    .raw
                    .run(&mut input, &mut output)
                    .map_err(|error| zstd_broken(&error))?;
                let made = output.pos();
                out.extend(piece.into_iter().take(made));
                if hint == 0 {
                    self.complete = true;
                    break;
                }
                if made < PIECE && chunk.get(input.pos()..).is_none_or(<[u8]>::is_empty) {
                    break;
                }
            }
        }
        Ok(())
    }
}

fn brotli(
    state: &mut BrotliState<Allocator, Allocator, Allocator>,
    ended: &mut bool,
    input: &[u8],
    out: &mut Vec<u8>,
) -> Out {
    let mut left = input.len();
    let (mut from, mut total) = (0, 0);
    while !*ended {
        let mut piece = vec![0; PIECE];
        let (mut room, mut made) = (PIECE, 0);
        let result = BrotliDecompressStream(
            &mut left, &mut from, input, &mut room, &mut made, &mut piece, &mut total, state,
        );
        out.extend(piece.into_iter().take(made));
        match result {
            BrotliResult::ResultSuccess => *ended = true,
            BrotliResult::NeedsMoreInput => break,
            BrotliResult::NeedsMoreOutput => {}
            BrotliResult::ResultFailure => {
                let mut code = format!("{:?}", state.error_code);
                let mut errno = state.error_code as i32;
                // The crate has one code for the padding of either kind of block; the original's
                // library tells the uncompressed one apart.
                if errno == -15 && (state.is_uncompressed != 0 || state.is_metadata != 0) {
                    (code, errno) = ("BROTLI_DECODER_ERROR_FORMAT_PADDING_1".to_owned(), -14);
                }
                return Err(Broken {
                    message: "Decompression failed".to_owned(),
                    code: code.replacen("BROTLI_DECODER", "ERR_", 1),
                    errno: f64::from(errno),
                });
            }
        }
    }
    Ok(())
}

impl Coding {
    fn push(&mut self, chunk: &[u8]) -> Result<Vec<u8>, Broken> {
        let mut out = Vec::new();
        match self {
            Coding::Gzip(gzip) => gzip.push(chunk, &mut out)?,
            Coding::Deflate(stream) => {
                if let Some(first) = chunk.first() {
                    stream
                        .get_or_insert_with(|| Box::new(Zlib::new(*first)))
                        .push(chunk, &mut out)?;
                }
            }
            Coding::Brotli { state, ended } => brotli(state, ended, chunk, &mut out)?,
            Coding::Zstd(stream) => stream.push(chunk, &mut out)?,
        }
        Ok(out)
    }

    /// The end of the input: only a cut zstd stream is refused.
    fn end(&self) -> Out {
        match self {
            Coding::Zstd(stream) if !stream.complete => Err(Broken {
                message: "unexpected end of file".to_owned(),
                code: "Z_BUF_ERROR".to_owned(),
                errno: -5.0,
            }),
            _ => Ok(()),
        }
    }
}

/// The codings of one response, the last applied first.
pub(crate) struct Decoder(Vec<Coding>);

fn failed(broken: Broken) -> Thrown {
    let cause = Thrown::from(ErrorInfo {
        name: "Error".to_owned(),
        message: broken.message.into(),
        code: Some(Value::from(broken.code)),
        errno: Some(broken.errno),
        ..ErrorInfo::default()
    });
    Thrown::caused("terminated", cause)
}

/// More codings than this are refused.
const MAX_CODINGS: usize = 5;

impl Decoder {
    pub(crate) fn none() -> Self {
        Self(Vec::new())
    }

    /// One unknown coding leaves the body as it came.
    pub(crate) fn new(content_encoding: &str, zstd: bool) -> Result<Self, Thrown> {
        let named = sb_js::to_lower_case(content_encoding);
        let count = named.split(',').count();
        if count > MAX_CODINGS {
            return Err(Thrown::error(format!(
                "too many content-encodings in response: {count}, maximum allowed is {MAX_CODINGS}"
            )));
        }
        let mut codings = Vec::new();
        for name in named.split(',').rev() {
            codings.push(match name.trim() {
                "x-gzip" | "gzip" => Coding::Gzip(Box::new(Gzip::new())),
                "deflate" => Coding::Deflate(None),
                "br" => Coding::Brotli {
                    state: Box::new(BrotliState::new(
                        StandardAlloc::default(),
                        StandardAlloc::default(),
                        StandardAlloc::default(),
                    )),
                    ended: false,
                },
                "zstd" if zstd => {
                    let mut raw = zstd::stream::raw::Decoder::new()
                        .map_err(|error| failed(zstd_broken(&error)))?;
                    // RFC 9659.
                    raw.set_parameter(DParameter::WindowLogMax(23))
                        .map_err(|error| failed(zstd_broken(&error)))?;
                    Coding::Zstd(Zstd {
                        raw,
                        complete: false,
                        over: false,
                    })
                }
                _ => return Ok(Self(Vec::new())),
            });
        }
        Ok(Self(codings))
    }

    pub(crate) fn push(&mut self, chunk: Vec<u8>) -> Result<Vec<u8>, Thrown> {
        self.0
            .iter_mut()
            .try_fold(chunk, |bytes, coding| coding.push(&bytes).map_err(failed))
    }

    pub(crate) fn end(&self) -> Result<(), Thrown> {
        self.0.iter().try_for_each(|c| c.end().map_err(failed))
    }
}
