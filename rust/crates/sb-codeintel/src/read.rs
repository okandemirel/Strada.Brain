//! `readFile` of a text, with the refusals Node has besides the system's.

use std::fs;
use std::io::Read;

use sb_log::node_fs;

/// The longest string V8 makes, in code units.
pub(crate) const MAX_STRING_LENGTH: usize = 0x1fff_ffe8;

/// The largest file `fs/promises` reads: 2 GiB less a byte.
const MAX_FILE_LENGTH: u64 = (1 << 31) - 1;

/// The `code` of the error Node throws, where it has one, and its message.
pub(crate) struct ReadError {
    pub(crate) code: Option<String>,
    pub(crate) message: String,
}

/// The code of a Node system error. An error that is not the system's is a NUL in the path.
pub(crate) fn code(error: &std::io::Error) -> String {
    if error.raw_os_error().is_none() {
        return "ERR_INVALID_ARG_VALUE".to_owned();
    }
    let reason = node_fs::reason(error);
    reason.split(':').next().unwrap_or_default().to_owned()
}

/// What `readFile(file, "utf-8")` of `fs/promises` settles to.
#[allow(clippy::disallowed_methods)] // UTF-8 is never shorter than its UTF-16 is in units.
pub(crate) fn read_utf8(file: &str) -> Result<String, ReadError> {
    let failed = |e: std::io::Error, at: &str| ReadError {
        code: Some(code(&e)),
        message: format!("{}, {at}", node_fs::reason(&e)),
    };
    let mut opened = fs::File::open(file).map_err(|e| {
        // Windows refuses the open of a folder; Node opens it and fails the read.
        if cfg!(windows)
            && e.kind() == std::io::ErrorKind::PermissionDenied
            && fs::metadata(file).is_ok_and(|m| m.is_dir())
        {
            failed(node_fs::node_error("EISDIR"), "read")
        } else {
            failed(e, &format!("open '{file}'"))
        }
    })?;
    let size = opened
        .metadata()
        .map_or(0, |m| if m.is_file() { m.len() } else { 0 });
    if size > MAX_FILE_LENGTH {
        return Err(ReadError {
            code: Some("ERR_FS_FILE_TOO_LARGE".to_owned()),
            message: format!("File size ({size}) is greater than 2 GiB"),
        });
    }
    let mut bytes = Vec::new();
    opened
        .read_to_end(&mut bytes)
        .map_err(|e| failed(e, "read"))?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if text.len() > MAX_STRING_LENGTH && sb_js::len16(&text) > MAX_STRING_LENGTH {
        return Err(ReadError {
            code: None,
            message: "Invalid string length".to_owned(),
        });
    }
    Ok(text)
}
