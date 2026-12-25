//! `inflateSync` and `inflateRawSync`, with zlib's own words for bad data: a reader of a file the
//! user named is shown them.

#![allow(unsafe_code)]

use std::ffi::{CStr, c_int};

use libz_rs_sys::{
    Z_BUF_ERROR, Z_DATA_ERROR, Z_NEED_DICT, Z_NO_FLUSH, Z_OK, Z_STREAM_END, inflate, inflateEnd,
    inflateInit2_, z_stream, zlibVersion,
};

/// How much room each call of `inflate` is given.
const CHUNK: usize = 16 * 1024;
/// Window bits of the zlib format.
pub const ZLIB: c_int = 15;
/// Window bits of a raw deflate stream.
pub const RAW: c_int = -15;

/// Ends the stream when the call is over, however it is over.
struct Stream(Box<z_stream>);

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: the stream was initialised, and is ended once.
        unsafe {
            inflateEnd(&mut *self.0);
        }
    }
}

/// The inflated bytes, or the message of the error Node throws.
pub fn decompress(data: &[u8], window_bits: c_int) -> Result<Vec<u8>, String> {
    let memory = || "Cannot create a Buffer that large".to_owned();
    let mut raw = Box::new(z_stream::default());
    // SAFETY: a default stream uses the library's allocator; the version and the size are its
    // own.
    let started = unsafe {
        inflateInit2_(
            &mut *raw,
            window_bits,
            zlibVersion(),
            size_of::<z_stream>() as c_int,
        )
    };
    if started != Z_OK {
        return Err("Init error".to_owned());
    }
    let mut stream = Stream(raw);
    let mut out = Vec::new();
    let mut left = data;
    let mut chunk = vec![0_u8; CHUNK];
    loop {
        let given = left.len().min(u32::MAX as usize);
        stream.0.next_in = left.as_ptr();
        stream.0.avail_in = given as u32;
        stream.0.next_out = chunk.as_mut_ptr();
        stream.0.avail_out = CHUNK as u32;
        // SAFETY: both buffers live across the call and are as long as the stream is told.
        let status = unsafe { inflate(&mut *stream.0, Z_NO_FLUSH) };
        let taken = given - stream.0.avail_in as usize;
        let made = CHUNK - stream.0.avail_out as usize;
        left = left.get(taken..).unwrap_or_default();
        out.try_reserve(made).map_err(|_| memory())?;
        out.extend_from_slice(chunk.get(..made).unwrap_or_default());
        match status {
            Z_STREAM_END => return Ok(out),
            Z_OK => {}
            Z_NEED_DICT => return Err("Missing dictionary".to_owned()),
            Z_BUF_ERROR => return Err("unexpected end of file".to_owned()),
            Z_DATA_ERROR if !stream.0.msg.is_null() => {
                // SAFETY: a message of the library is a static, terminated string.
                let message = unsafe { CStr::from_ptr(stream.0.msg) };
                return Err(message.to_string_lossy().into_owned());
            }
            other => return Err(format!("zlib error {other}")),
        }
    }
}
