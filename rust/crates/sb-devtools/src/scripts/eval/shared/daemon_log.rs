//! The daemon log and the archives the logger rotated it into.

use std::ffi::{CStr, c_int};

use libz_rs_sys::{
    Z_BUF_ERROR, Z_DATA_ERROR, Z_NEED_DICT, Z_NO_FLUSH, Z_OK, Z_STREAM_END, inflate, inflateEnd,
    inflateInit2_, inflateReset, z_stream, zlibVersion,
};
use sb_js::json::{Value, parse};

use super::js::{ScoreError, as_string, is_record, is_str, prop, regex};
use super::sqlite_ro::{exists, node_message};

pub const BOOT_STARTED: &str = "Bootstrapping Strada Brain";
pub const MCP_LOADED: &str = "Loaded Strada.MCP tools into main toolchain";
pub const MCP_NOT_LOADED: [&str; 2] = [
    "Failed to load Strada.MCP tools",
    "Refused to load Strada.MCP from inside the Unity project",
];
pub const BOOT_REPORT: &str = "Boot report";
pub const PROVIDER_CALL: &str = "Provider call";
pub const PROVIDER_CALL_FAILED: &str = "Provider call failed";

/// `LOG_MESSAGES`: the lines the scorecard reads.
fn is_log_message(message: &Value) -> bool {
    [
        BOOT_STARTED,
        MCP_LOADED,
        BOOT_REPORT,
        PROVIDER_CALL,
        PROVIDER_CALL_FAILED,
    ]
    .iter()
    .chain(MCP_NOT_LOADED.iter())
    .any(|known| is_str(message, known))
}

/// `parseLogTime`: the logger writes local wall time without a zone.
#[must_use]
pub fn parse_log_time(raw: &Value) -> f64 {
    let Some(raw) = as_string(raw) else {
        return f64::NAN;
    };
    let mut units = raw.units().to_vec();
    let shape = b"dddd-dd-dd dd:dd:dd";
    let local = units.len() == shape.len()
        && units.iter().zip(shape).all(|(&u, &s)| {
            if s == b'd' {
                (u16::from(b'0')..=u16::from(b'9')).contains(&u)
            } else {
                u == u16::from(s)
            }
        });
    if local && let Some(space) = units.get_mut(10) {
        *space = u16::from(b'T');
    }
    sb_js::date::parse(&String::from_utf16_lossy(&units))
}

#[derive(Clone, Debug, PartialEq)]
pub struct LogFile {
    pub path: String,
    pub n: f64,
    pub gz: bool,
}

/// `path.basename(path, ext)`.
fn base_without(path: &str, ext: &str) -> String {
    let base = sb_js::path::basename(path);
    match base.strip_suffix(ext) {
        Some(short) if !short.is_empty() => short.to_owned(),
        _ => base.to_owned(),
    }
}

/// `s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")`.
fn escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if ".*+?^${}()|[]\\".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// `logFiles`: the archives beside the log, oldest first, then the log.
pub fn log_files(path: &str) -> Result<Vec<LogFile>, ScoreError> {
    let ext = sb_js::path::extname(path);
    let base = base_without(path, ext);
    let mut archive = regex(
        &format!("^{}(\\d+){}(\\.gz)?$", escape(&base), escape(ext)),
        "",
    )?;
    let dir = sb_js::path::dirname(path);
    // No directory: no archives.
    let entries = sb_js::dir::read_dir_sorted(&dir).unwrap_or_default();
    let mut archives = Vec::new();
    for entry in entries {
        let name: Vec<u16> = entry.name.encode_utf16().collect();
        archive.last_index = 0;
        let Some(m) = archive.try_exec(&name)? else {
            continue;
        };
        let digits = m.group(&name, 1).map(String::from_utf16_lossy);
        archives.push(LogFile {
            path: sb_js::path::join(&[&dir, &entry.name]),
            n: sb_js::number::to_number(&digits.unwrap_or_default()),
            gz: m.group(&name, 2).is_some(),
        });
    }
    archives.sort_by(|a, b| b.n.total_cmp(&a.n));
    archives.push(LogFile {
        path: path.to_owned(),
        n: 0.0,
        gz: false,
    });
    Ok(archives)
}

/// Ends the stream when the call is over, however it is over.
#[allow(unsafe_code)]
mod gzip {
    use super::*;

    struct Stream(Box<z_stream>);

    impl Drop for Stream {
        fn drop(&mut self) {
            // SAFETY: the stream was initialised, and is ended once.
            unsafe {
                inflateEnd(&mut *self.0);
            }
        }
    }

    const CHUNK: usize = 16 * 1024;
    /// Window bits of the gzip format.
    const GZIP: c_int = 15 + 16;

    /// `gunzipSync`, with zlib's words for bad data: members one after the other, and the
    /// zero bytes that may follow the last one left alone.
    pub fn gunzip(data: &[u8]) -> Result<Vec<u8>, String> {
        let memory = || "Cannot create a Buffer that large".to_owned();
        let mut raw = Box::new(z_stream::default());
        // SAFETY: a default stream uses the library's allocator; the version and the size are
        // its own.
        let started = unsafe {
            inflateInit2_(
                &mut *raw,
                GZIP,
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
                Z_STREAM_END => {
                    if left.first().is_none_or(|&next| next == 0) {
                        return Ok(out);
                    }
                    // SAFETY: the stream is initialised.
                    unsafe {
                        inflateReset(&mut *stream.0);
                    }
                }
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
}

/// One log file's text, or why it cannot be read.
pub fn read_log_file(file: &LogFile) -> Result<String, String> {
    let path = &file.path;
    let opened = std::fs::File::open(sb_js::path::named(path))
        .map_err(|e| node_message(&e, &format!("open '{path}'")))?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut &opened, &mut bytes).map_err(|e| node_message(&e, "read"))?;
    if file.gz {
        bytes = gzip::gunzip(&bytes)?;
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// A file of the log as read: its cause when it could not be.
#[derive(Clone, Debug)]
pub struct ReadFile {
    pub path: String,
    pub cause: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ProviderCall {
    pub at: f64,
    /// `None` is the original's `null`.
    pub chat_id: Option<sb_js::JsString>,
    pub ok: bool,
}

#[derive(Clone, Debug)]
pub struct Boot {
    /// `entry.timestamp ?? null`.
    pub at: Value,
    pub file: usize,
    pub loads: Vec<Value>,
    pub refusals: Vec<Value>,
    pub reported: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Log {
    /// Set when there is no log at all.
    pub cause: Option<String>,
    pub files: Vec<ReadFile>,
    pub boots: Vec<Boot>,
    pub provider_calls: Vec<ProviderCall>,
}

pub fn read_log(path: &str) -> Result<Log, ScoreError> {
    let mut log = Log::default();
    if !exists(path) {
        log.cause = Some(format!("daemon log not found at {path}"));
        return Ok(log);
    }
    let mut current: Option<usize> = None;
    for file in log_files(path)? {
        let text = match read_log_file(&file) {
            Ok(text) => text,
            Err(cause) => {
                log.files.push(ReadFile {
                    path: file.path,
                    cause: Some(cause),
                });
                continue;
            }
        };
        log.files.push(ReadFile {
            path: file.path,
            cause: None,
        });
        for line in text.split('\n') {
            if !line.starts_with('{') {
                continue;
            }
            let Ok(entry) = parse(sb_js::trim(line)) else {
                continue;
            };
            if !is_record(&entry) || !is_log_message(prop(&entry, "message")) {
                continue;
            }
            let message = prop(&entry, "message");
            let ok = is_str(message, PROVIDER_CALL);
            if ok || is_str(message, PROVIDER_CALL_FAILED) {
                log.provider_calls.push(ProviderCall {
                    at: parse_log_time(prop(&entry, "timestamp")),
                    chat_id: as_string(prop(&entry, "chatId")).cloned(),
                    ok,
                });
                continue;
            }
            if is_str(message, BOOT_STARTED) {
                let at = match prop(&entry, "timestamp") {
                    Value::Undefined => Value::Null,
                    other => other.clone(),
                };
                current = Some(log.boots.len());
                log.boots.push(Boot {
                    at,
                    file: log.files.len() - 1,
                    loads: Vec::new(),
                    refusals: Vec::new(),
                    reported: false,
                });
            } else if let Some(boot) = current.and_then(|i| log.boots.get_mut(i)) {
                if is_str(message, MCP_LOADED) {
                    boot.loads.push(entry);
                } else if is_str(message, BOOT_REPORT) {
                    boot.reported = true;
                } else {
                    boot.refusals.push(entry);
                }
            }
            // A line of a boot that rotated out of the oldest archive is left.
        }
    }
    Ok(log)
}

/// Why rung 1 cannot name the newest boot, or `None` when it can.
#[must_use]
pub fn newest_boot_unknown(log: &Log, log_path: &str) -> Option<String> {
    let newest = log.boots.last();
    // A file that could not be read and is newer than the newest boot read may hold a newer one.
    let after: Vec<String> = log
        .files
        .iter()
        .enumerate()
        .filter(|(i, _)| newest.is_none_or(|boot| *i > boot.file))
        .filter_map(|(_, f)| {
            let cause = f.cause.as_ref().filter(|c| !c.is_empty())?;
            Some(format!("{}, which could not be read ({cause})", f.path))
        })
        .collect();
    if !after.is_empty() {
        return Some(format!("the newest boot may be in {}", after.join("; ")));
    }
    if newest.is_none() {
        return Some(format!(
            "no boot marker (\"{BOOT_STARTED}\") in {log_path} or its rotated archives"
        ));
    }
    None
}
