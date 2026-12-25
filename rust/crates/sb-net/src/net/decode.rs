//! `content-encoding`, undone as undici does it: a cut stream ends quietly.

use std::io::{self, Write};

use sb_js::json::Value;

use crate::net::thrown::{ErrorInfo, Thrown};

enum Coding {
    Gzip(flate2::write::MultiGzDecoder<Vec<u8>>),
    /// Zlib or raw, told by the first byte.
    Deflate(Option<Deflate>),
    Brotli(Box<brotli_decompressor::DecompressorWriter<Vec<u8>>>),
    Zstd(Box<zstd::stream::write::Decoder<'static, Vec<u8>>>),
}

enum Deflate {
    Zlib(flate2::write::ZlibDecoder<Vec<u8>>),
    Raw(flate2::write::DeflateDecoder<Vec<u8>>),
}

fn feed(writer: &mut impl Write, chunk: &[u8]) -> io::Result<()> {
    writer.write_all(chunk)?;
    writer.flush()
}

impl Coding {
    fn push(&mut self, chunk: &[u8]) -> io::Result<Vec<u8>> {
        match self {
            Coding::Gzip(w) => {
                feed(w, chunk)?;
                Ok(std::mem::take(w.get_mut()))
            }
            Coding::Deflate(decoder) => {
                let Some(first) = chunk.first() else {
                    return Ok(Vec::new());
                };
                let decoder = decoder.get_or_insert_with(|| {
                    if first & 0x0f == 0x08 {
                        Deflate::Zlib(flate2::write::ZlibDecoder::new(Vec::new()))
                    } else {
                        Deflate::Raw(flate2::write::DeflateDecoder::new(Vec::new()))
                    }
                });
                match decoder {
                    Deflate::Zlib(w) => {
                        feed(w, chunk)?;
                        Ok(std::mem::take(w.get_mut()))
                    }
                    Deflate::Raw(w) => {
                        feed(w, chunk)?;
                        Ok(std::mem::take(w.get_mut()))
                    }
                }
            }
            Coding::Brotli(w) => {
                feed(w.as_mut(), chunk)?;
                Ok(std::mem::take(w.get_mut()))
            }
            Coding::Zstd(w) => {
                feed(w.as_mut(), chunk)?;
                Ok(std::mem::take(w.get_mut()))
            }
        }
    }
}

/// The codings of one response, the last applied first.
pub(crate) struct Decoder(Vec<Coding>);

fn failed(error: io::Error) -> Thrown {
    let cause = Thrown::from(ErrorInfo {
        name: "Error".to_owned(),
        message: "incorrect header check".into(),
        code: Some(Value::from("Z_DATA_ERROR")),
        errno: Some(-3.0),
        ..ErrorInfo::default()
    });
    let _ = error;
    Thrown::caused("terminated", cause)
}

impl Decoder {
    /// One unknown coding leaves the body as it came.
    pub(crate) fn new(content_encoding: &str, zstd: bool) -> Result<Self, Thrown> {
        let mut codings = Vec::new();
        for name in content_encoding.to_ascii_lowercase().split(',').rev() {
            codings.push(match name.trim() {
                "x-gzip" | "gzip" => Coding::Gzip(flate2::write::MultiGzDecoder::new(Vec::new())),
                "deflate" => Coding::Deflate(None),
                "br" => Coding::Brotli(Box::new(brotli_decompressor::DecompressorWriter::new(
                    Vec::new(),
                    4096,
                ))),
                "zstd" if zstd => Coding::Zstd(Box::new(
                    zstd::stream::write::Decoder::new(Vec::new()).map_err(failed)?,
                )),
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
}
