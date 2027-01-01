//! `dashboard/workspace-routes.ts`: the file explorer of the portal.
//!
//! - `GET /api/workspace/files?path=<dir>`: a directory listing.
//! - `GET /api/workspace/file?path=<file>`: a file's content and language.
//!
//! Every path is checked before the file system is touched, and again where it really
//! leads. The `fs/promises` calls are ready at once until `sb_rt` runs file calls off the
//! spine.

use std::fs;
use std::future::ready;
use std::io::{self, ErrorKind};

use sb_js::json::Value;
use sb_js::path::{self as posix, win32};
use sb_rt::start;
use sb_security::security::path_guard::is_sensitive_path;
use sb_values::dashboard::workspace_routes::detect_language;

use super::server_types::{answer, object, search_params};
use crate::channels::web::transport::http::{Exchange, Response};

/// Bulky or VCS-internal directories the explorer never browses. Which files are secret is
/// path-guard's list, not this one.
const EXPLORER_EXCLUDED_DIRS: [&str; 4] =
    ["node_modules", ".git/objects", ".git/refs", ".git/hooks"];

const MAX_DEPTH: usize = 10;

/// The largest file read and returned.
const MAX_FILE_SIZE: u64 = 1_048_576;

const NO_CACHE_HEADERS: [(&str, &str); 3] = [
    ("Content-Type", "application/json"),
    ("Cache-Control", "no-store, no-cache, must-revalidate"),
    ("Pragma", "no-cache"),
];

// =============================================================================
// PATH SECURITY
// =============================================================================

/// `path.PlatformPath`: whose rules a path is read by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathApi {
    Posix,
    Win32,
}

fn cwd() -> String {
    std::env::current_dir()
        .map(|dir| dir.to_string_lossy().into_owned())
        .unwrap_or_default()
}

impl PathApi {
    /// The rules of the platform this runs on.
    pub fn native() -> Self {
        if cfg!(windows) {
            PathApi::Win32
        } else {
            PathApi::Posix
        }
    }

    fn normalize(self, p: &str) -> String {
        match self {
            PathApi::Posix => posix::normalize(p),
            PathApi::Win32 => win32::normalize(p),
        }
    }

    fn resolve(self, parts: &[&str]) -> String {
        match self {
            PathApi::Posix => posix::resolve(parts, cwd),
            PathApi::Win32 => win32::resolve(parts, cwd),
        }
    }

    fn relative(self, from: &str, to: &str) -> String {
        match self {
            PathApi::Posix => posix::relative(from, to, cwd),
            PathApi::Win32 => win32::relative(from, to, cwd),
        }
    }

    pub(crate) fn is_absolute(self, p: &str) -> bool {
        match self {
            PathApi::Posix => posix::is_absolute(p),
            PathApi::Win32 => win32::is_absolute(p),
        }
    }
}

/// `PathSafetyResult`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathSafetyResult {
    pub safe: bool,
    pub resolved: String,
    pub error: Option<String>,
}

fn unsafe_because(error: impl Into<String>) -> PathSafetyResult {
    PathSafetyResult {
        safe: false,
        resolved: String::new(),
        error: Some(error.into()),
    }
}

/// Validate a requested path against the project root: null bytes, traversal, containment,
/// depth, then the denylist.
pub fn is_path_safe(requested: &str, project_root: &str, api: PathApi) -> PathSafetyResult {
    if requested.contains('\0') {
        return unsafe_because("Invalid path: null bytes");
    }
    let normalized = api.normalize(requested);
    if normalized.contains("..") {
        return unsafe_because("Path traversal rejected");
    }
    let resolved = api.resolve(&[project_root, &normalized]);
    if is_outside_root(project_root, &resolved, api) {
        return unsafe_because("Path outside project");
    }
    let rel = api.relative(project_root, &resolved);
    if segments_of(&rel).len() > MAX_DEPTH {
        return unsafe_because("Path too deep");
    }
    if let Some(denied) = denied_reason(&rel) {
        return unsafe_because(format!("Path denied: {denied}"));
    }
    PathSafetyResult {
        safe: true,
        resolved,
        error: None,
    }
}

/// Is `target` outside `root`? An absolute answer of `relative` means there is no relative
/// way there at all: another drive or a UNC share on Windows.
fn is_outside_root(root: &str, target: &str, api: PathApi) -> bool {
    let rel = api.relative(root, target);
    rel.starts_with("..") || api.is_absolute(&rel) || api.resolve(&[root, &rel]) != target
}

fn segments_of(rel: &str) -> Vec<&str> {
    rel.split(['/', '\\'])
        .filter(|segment| !segment.is_empty())
        .collect()
}

/// A path as Windows opens it: an NTFS stream suffix is dropped and trailing dots and
/// spaces are stripped from every segment. It can only make the check stricter.
fn win32_opened_form<'a>(segments: &[&'a str]) -> Vec<&'a str> {
    segments
        .iter()
        .map(|segment| {
            segment
                .split_once(':')
                .map_or(*segment, |(name, _)| name)
                .trim_end_matches(['.', ' '])
        })
        .collect()
}

/// Why a project-relative path may not be served, or `None` when it may.
fn denied_reason(rel: &str) -> Option<&'static str> {
    let segments = segments_of(rel);
    for form in [segments.clone(), win32_opened_form(&segments)] {
        let joined = form.join("/");
        let padded = format!("/{}/", sb_js::to_lower_case(&joined));
        for excluded in EXPLORER_EXCLUDED_DIRS {
            if padded.contains(&format!("/{excluded}/")) {
                return Some(excluded);
            }
        }
        // The list is fixed; a pattern that fails to run is taken as a match of nothing.
        if is_sensitive_path(&joined).unwrap_or_default() {
            return Some("sensitive file");
        }
    }
    None
}

// =============================================================================
// ROUTE HANDLER
// =============================================================================

fn json_response(res: &Response, status: u16, body: &Value) {
    let _ = answer(res, status, &NO_CACHE_HEADERS, body);
}

fn refuse(res: &Response, status: u16, error: &str) {
    json_response(res, status, &object([("error", error.into())]));
}

/// Where a checked path really leads.
enum RealPath {
    Ok(String),
    Escaped,
    Denied,
    NotFound,
    Failed,
}

fn real_path(path: &str) -> io::Result<String> {
    // `fs/promises` `realpath`: on Windows without the `\\?\` of the system's own answer.
    Ok(sb_log::node_fs::canonicalize(path)?
        .to_string_lossy()
        .into_owned())
}

/// The lexical check never sees where a symlink, a case variant or a Windows alias lands:
/// the resolved path must still be in the root and must not itself be denied.
async fn verify_real_path(resolved: String, project_root: String) -> RealPath {
    let api = PathApi::native();
    let both = async {
        let real = ready(real_path(&resolved)).await?;
        let project = ready(real_path(&project_root)).await?;
        Ok::<_, io::Error>((real, project))
    };
    match both.await {
        Ok((real, project)) => {
            if is_outside_root(&project, &real, api) {
                RealPath::Escaped
            } else if denied_reason(&api.relative(&project, &real)).is_some() {
                RealPath::Denied
            } else {
                RealPath::Ok(real)
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => RealPath::NotFound,
        Err(_) => RealPath::Failed,
    }
}

/// The answer of a real path that may not be used.
fn refuse_real(res: &Response, real: RealPath, missing: &str) -> Option<String> {
    let (status, error) = match real {
        RealPath::Ok(real) => return Some(real),
        RealPath::Escaped => (403, "Path escapes project boundary"),
        RealPath::Denied => (403, "Path denied"),
        RealPath::NotFound => (404, missing),
        RealPath::Failed => (500, "Failed to access path"),
    };
    refuse(res, status, error);
    None
}

/// The answer of a file system call that failed after the path was checked.
fn refuse_io(res: &Response, error: &io::Error, missing: &str, failed: &str) {
    if error.kind() == ErrorKind::NotFound {
        refuse(res, 404, missing);
    } else if sb_log::node_fs::code(error) == "EACCES" {
        // `EACCES` only: `EPERM`, which Windows says for a denied access, is answered as any
        // other failure.
        refuse(res, 403, "Access denied");
    } else {
        refuse(res, 500, failed);
    }
}

/// The `path` parameter and where it points, or the refusal that was answered.
fn requested_path(url: &str, res: &Response, project_root: &str) -> Option<(String, String)> {
    let params = search_params(url);
    let Some(requested) = params.get("path").filter(|p| !p.is_empty()) else {
        refuse(res, 400, "Missing required query parameter: path");
        return None;
    };
    let check = is_path_safe(requested, project_root, PathApi::native());
    if !check.safe {
        refuse(res, 403, check.error.as_deref().unwrap_or("Access denied"));
        return None;
    }
    Some((requested.to_owned(), check.resolved))
}

struct Entry {
    name: String,
    kind: &'static str,
}

/// `readdir(path, {withFileTypes: true})`: libuv gives the names in byte order.
fn read_dir(path: &str) -> io::Result<Vec<Entry>> {
    let mut found = fs::read_dir(path)?.collect::<io::Result<Vec<_>>>()?;
    found.sort_by_key(fs::DirEntry::file_name);
    found
        .into_iter()
        .map(|entry| {
            let kind = entry.file_type()?;
            Ok(Entry {
                name: entry.file_name().to_string_lossy().into_owned(),
                kind: if kind.is_dir() {
                    "directory"
                } else if kind.is_file() {
                    "file"
                } else {
                    "other"
                },
            })
        })
        .collect()
}

async fn list_directory(res: Response, project_root: String, path: String, resolved: String) {
    let real = verify_real_path(resolved, project_root).await;
    let Some(real) = refuse_real(&res, real, "Directory not found") else {
        return;
    };
    let listed = async {
        if !ready(fs::metadata(&real)).await?.is_dir() {
            return Ok(None);
        }
        ready(read_dir(&real)).await.map(Some)
    };
    match listed.await {
        Ok(None) => refuse(&res, 400, "Path is not a directory"),
        Ok(Some(mut entries)) => {
            // Directories first, then by name.
            entries.sort_by(|a, b| {
                (a.kind != "directory")
                    .cmp(&(b.kind != "directory"))
                    .then_with(|| sb_js::locale_compare(&a.name, &b.name))
            });
            let entries = entries
                .into_iter()
                .map(|entry| object([("name", entry.name.into()), ("type", entry.kind.into())]))
                .collect();
            json_response(
                &res,
                200,
                &object([("entries", Value::Array(entries)), ("path", path.into())]),
            );
        }
        Err(error) => refuse_io(
            &res,
            &error,
            "Directory not found",
            "Failed to list directory",
        ),
    }
}

async fn send_file(res: Response, project_root: String, path: String, resolved: String) {
    let real = verify_real_path(resolved, project_root).await;
    let Some(real) = refuse_real(&res, real, "File not found") else {
        return;
    };
    let read = async {
        let found = ready(fs::metadata(&real)).await?;
        if !found.is_file() {
            return Ok(Err((400, object([("error", "Path is not a file".into())]))));
        }
        if found.len() > MAX_FILE_SIZE {
            let body = object([
                ("error", "File too large".into()),
                ("maxBytes", Value::Number(MAX_FILE_SIZE as f64)),
            ]);
            return Ok(Err((413, body)));
        }
        let bytes = ready(fs::read(&real)).await?;
        Ok::<_, io::Error>(Ok((bytes, found.len())))
    };
    match read.await {
        Ok(Err((status, body))) => json_response(&res, status, &body),
        Ok(Ok((bytes, size))) => {
            let language = detect_language(&path);
            json_response(
                &res,
                200,
                &object([
                    (
                        "content",
                        String::from_utf8_lossy(&bytes).into_owned().into(),
                    ),
                    ("language", language.into()),
                    ("path", path.into()),
                    ("size", Value::Number(size as f64)),
                ]),
            );
        }
        Err(error) => refuse_io(&res, &error, "File not found", "Failed to read file"),
    }
}

/// Handle `/api/workspace/*`. `false` when the request is not this module's.
pub fn handle_workspace_route(
    url: &str,
    method: &str,
    exchange: &Exchange,
    project_root: Option<&str>,
) -> bool {
    if !url.starts_with("/api/workspace") {
        return false;
    }
    let res = &exchange.res;
    let Some(project_root) = project_root.filter(|root| !root.is_empty()) else {
        refuse(res, 400, "Project path not configured");
        return true;
    };
    let is_route = |route: &str| {
        url.strip_prefix(route)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('?'))
    };
    if method == "GET" && is_route("/api/workspace/files") {
        if let Some((path, resolved)) = requested_path(url, res, project_root) {
            drop(start(list_directory(
                res.clone(),
                project_root.to_owned(),
                path,
                resolved,
            )));
        }
        return true;
    }
    if method == "GET" && is_route("/api/workspace/file") {
        if let Some((path, resolved)) = requested_path(url, res, project_root) {
            drop(start(send_file(
                res.clone(),
                project_root.to_owned(),
                path,
                resolved,
            )));
        }
        return true;
    }
    // No match within /api/workspace.
    refuse(res, 404, "Workspace endpoint not found");
    true
}
