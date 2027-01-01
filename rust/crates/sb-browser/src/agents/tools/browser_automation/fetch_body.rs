//! URL helpers, and the reading of response bodies for delivery.

use std::fs::File;
use std::io::Write;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::number::to_number;
use sb_js::whatwg_url::parse_url;
use sb_js::{path, to_lower_case};
use sb_net::net::{Body, Response};
use sb_rt::common::rename::FsError;
use sb_rt::{start, yield_now};
use sb_security::security::browser_security::{FetchResponse, discard_body};

use super::error::{BrowserError, thrown};
use super::host::{PolicyRequest, caught, io};

pub(crate) const MB_IN_BYTES: f64 = 1024.0 * 1024.0;

/// The largest credentialed sub-resource body delivered at all.
pub const SUBRESOURCE_MAX_SPOOL_BYTES: f64 = 256.0 * MB_IN_BYTES;

/// Where credentialed sub-resource bodies too large for memory are spooled.
const SUBRESOURCE_SPOOL_PREFIX: &str = "strada-subresource-";

/// The URL as Chromium reports it in a request.
pub(crate) fn normalize_url(url: &str) -> String {
    parse_url(url, None).map_or_else(|| url.to_owned(), |parsed| parsed.href)
}

pub(crate) fn scheme_of(url: &str) -> String {
    let Some((scheme, _)) = url.split_once(':') else {
        return String::new();
    };
    let mut bytes = scheme.bytes();
    let valid = bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
        && bytes.all(|b| b.is_ascii_alphanumeric() || b"+.-".contains(&b));
    if valid {
        format!("{}:", to_lower_case(scheme))
    } else {
        String::new()
    }
}

pub(crate) fn is_document_request(request: &dyn PolicyRequest) -> bool {
    request.is_navigation_request() || request.resource_type() == "document"
}

/// The base a relative reference inside a response body resolves against: the origin plus the
/// directory of the path.
pub fn relative_base_of(url: &str) -> String {
    match parse_url(url, None) {
        Some(parsed) => {
            let directory = parsed
                .pathname
                .rfind('/')
                .and_then(|at| parsed.pathname.get(..=at))
                .unwrap_or_default();
            format!("{}{directory}", parsed.origin)
        }
        None => url.to_owned(),
    }
}

/// The transport's own response, which holds the headers to iterate and the body to read.
pub(crate) fn net_response(response: &FetchResponse) -> Option<Rc<Response>> {
    response.source.clone()?.downcast::<Response>().ok()
}

fn read_error(thrown: sb_net::net::Thrown) -> BrowserError {
    BrowserError::Thrown(AppError::from(thrown))
}

/// `mkdtemp`'s folder: only its owner enters. Windows has no such mode.
fn private_folder() -> std::fs::DirBuilder {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
}

/// `open(file, "w", 0o600)`.
fn private_file() -> std::fs::OpenOptions {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
}

fn fs_error(error: &std::io::Error, at: &str) -> BrowserError {
    thrown(FsError::new(error, at).message)
}

/// Reads a body fully, refusing past `max_bytes` (cancels the stream).
pub(crate) async fn read_bounded(
    response: FetchResponse,
    max_bytes: f64,
) -> Result<Rc<[u8]>, BrowserError> {
    let declared = response.headers.get("content-length");
    if let Some(declared) = declared.filter(|d| !d.is_empty() && to_number(d) > max_bytes) {
        start(discard_body(response.body.clone())).await;
        return Err(thrown(format!(
            "Document exceeds {max_bytes} bytes (content-length {declared})"
        )));
    }
    let Some(body) = net_response(&response).and_then(|r| r.body.clone()) else {
        return Ok(Rc::from([]));
    };
    let mut all: Vec<u8> = Vec::new();
    while let Some(chunk) = body.read().await.map_err(read_error)? {
        if (all.len() + chunk.len()) as f64 > max_bytes {
            caught(body.cancel()).await;
            return Err(thrown(format!("Document exceeds {max_bytes} bytes")));
        }
        all.extend_from_slice(&chunk);
    }
    Ok(Rc::from(all))
}

/// The spool directory of one delivery; dropping it removes it.
#[derive(Debug)]
pub(crate) struct Spool {
    directory: String,
}

impl Drop for Spool {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

/// A body ready for `route.fulfill`: in memory, or spooled to `path`.
#[derive(Default)]
pub(crate) struct DeliverableBody {
    pub body: Option<Rc<[u8]>>,
    pub path: Option<String>,
    pub _spool: Option<Spool>,
}

/// `os.tmpdir()`.
fn tmpdir(env: impl Fn(&str) -> Option<String>) -> String {
    if cfg!(windows) {
        return sb_log::node_process::windows_tmpdir(env);
    }
    let directory = ["TMPDIR", "TMP", "TEMP"]
        .into_iter()
        .find_map(|name| env(name).filter(|v| !v.is_empty()))
        .unwrap_or_else(|| "/tmp".to_owned());
    match directory.strip_suffix('/') {
        Some(cut) if !cut.is_empty() => cut.to_owned(),
        _ => directory,
    }
}

/// `mkdtemp(prefix)`.
fn make_temp_dir(prefix: &str) -> Result<Spool, BrowserError> {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    loop {
        let mut random = [0u8; 6];
        getrandom::fill(&mut random).map_err(|e| thrown(e.to_string()))?;
        let suffix: String = random
            .iter()
            .filter_map(|b| LETTERS.get(usize::from(*b) % LETTERS.len()))
            .map(|&b| char::from(b))
            .collect();
        let directory = format!("{prefix}{suffix}");
        match private_folder().create(&directory) {
            Ok(()) => return Ok(Spool { directory }),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(fs_error(&e, &format!("mkdtemp '{prefix}XXXXXX'"))),
        }
    }
}

/// Reads a sub-resource body for delivery, keeping at most `memory_max_bytes` in memory and
/// spooling the rest to a temporary file, up to `spool_max_bytes` in total.
pub(crate) async fn read_for_delivery(
    response: FetchResponse,
    memory_max_bytes: f64,
    spool_max_bytes: f64,
) -> Result<Rc<DeliverableBody>, BrowserError> {
    let declared = response.headers.get("content-length");
    if let Some(declared) = declared.filter(|d| !d.is_empty() && to_number(d) > spool_max_bytes) {
        start(discard_body(response.body.clone())).await;
        return Err(thrown(format!(
            "Sub-resource exceeds {spool_max_bytes} bytes (content-length {declared})"
        )));
    }
    let Some(body) = net_response(&response).and_then(|r| r.body.clone()) else {
        return Ok(Rc::new(DeliverableBody {
            body: Some(Rc::from([])),
            ..DeliverableBody::default()
        }));
    };
    let mut spool = None;
    let outcome = deliver(body, memory_max_bytes, spool_max_bytes, &mut spool).await;
    if outcome.is_err() {
        // `await cleanup()`, which removes the spool if there is one.
        match spool.take() {
            Some(_) => io(()).await,
            None => yield_now().await,
        }
    }
    outcome
}

async fn deliver(
    body: Body,
    memory_max_bytes: f64,
    spool_max_bytes: f64,
    spool: &mut Option<(Spool, String, File)>,
) -> Result<Rc<DeliverableBody>, BrowserError> {
    let mut held: Vec<u8> = Vec::new();
    let mut total = 0.0;
    while let Some(chunk) = body.read().await.map_err(read_error)? {
        total += chunk.len() as f64;
        if total > spool_max_bytes {
            caught(body.cancel()).await;
            return Err(thrown(format!(
                "Sub-resource exceeds {spool_max_bytes} bytes"
            )));
        }
        if spool.is_none() && total > memory_max_bytes {
            let env = |name: &str| sb_log::runtime_paths::env_var(name);
            let prefix = path::join(&[&tmpdir(env), SUBRESOURCE_SPOOL_PREFIX]);
            let directory = io(make_temp_dir(&prefix)).await?;
            let file_path = path::join(&[&directory.directory, "body.bin"]);
            // 0o600: the spool holds a credentialed response body.
            let mut file = io(private_file().open(&file_path))
                .await
                .map_err(|e| fs_error(&e, &format!("open '{file_path}'")))?;
            io(file.write_all(&held))
                .await
                .map_err(|e| fs_error(&e, "write"))?;
            held = Vec::new();
            *spool = Some((directory, file_path, file));
        }
        match spool {
            Some((_, _, file)) => io(file.write_all(&chunk))
                .await
                .map_err(|e| fs_error(&e, "write"))?,
            None => held.extend_from_slice(&chunk),
        }
    }
    Ok(Rc::new(match spool.take() {
        Some((directory, file_path, file)) => {
            drop(file);
            io(()).await; // handle.close()
            DeliverableBody {
                body: None,
                path: Some(file_path),
                _spool: Some(directory),
            }
        }
        None => DeliverableBody {
            body: Some(Rc::from(held)),
            ..DeliverableBody::default()
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::tmpdir;

    #[cfg(windows)]
    #[test]
    fn the_temporary_directory_is_nodes() {
        let of = |set: &[(&str, &str)]| {
            tmpdir(|name| Some(set.iter().find(|(n, _)| *n == name)?.1.to_owned()))
        };
        assert_eq!(
            of(&[("TMPDIR", "X:\\z"), ("TMP", "X:\\y"), ("TEMP", "X:\\x\\")]),
            "X:\\x"
        );
        assert_eq!(
            of(&[("TMPDIR", "X:\\z"), ("SystemRoot", "X:\\W")]),
            "X:\\W\\temp"
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_temporary_directory_is_nodes() {
        let of = |set: &[(&str, &str)]| {
            let set: Vec<(String, String)> = set
                .iter()
                .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
                .collect();
            tmpdir(move |name| Some(set.iter().find(|(n, _)| n == name)?.1.clone()))
        };
        assert_eq!(of(&[]), "/tmp");
        assert_eq!(of(&[("TMPDIR", ""), ("TMP", "/x"), ("TEMP", "/y")]), "/x");
        assert_eq!(of(&[("TEMP", "/y/")]), "/y");
        assert_eq!(of(&[("TMPDIR", "/"), ("TMP", "/x")]), "/");
    }
}
