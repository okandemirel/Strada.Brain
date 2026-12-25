//! `utils/media-processor.ts`: download, validate and convert media for LLM vision.

use std::rc::Rc;

use sb_contracts::types::index::ImageSource;
use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, parse_int, round};
use sb_js::whatwg_url::parse_url;
use sb_js::{to_lower_case, trim};
use sb_log::{Meta, get_logger};
use sb_rt::{AbortController, AbortReason, set_timeout, start};
use sb_security::security::browser_security::{
    Dispose, FetchError, FetchWithPolicyOptions, PinnedTransport, ResponseBody, TargetResolver,
    discard_body, fetch_with_policy, is_forbidden_address, normalize_ip_literal,
};

use crate::net::{Response, Thrown, url::basic_base64};

pub const MAX_IMAGE_SIZE: f64 = 20.0 * 1024.0 * 1024.0;
pub const MAX_VIDEO_SIZE: f64 = 50.0 * 1024.0 * 1024.0;
pub const MAX_AUDIO_SIZE: f64 = 25.0 * 1024.0 * 1024.0;
pub const MAX_DOCUMENT_SIZE: f64 = 10.0 * 1024.0 * 1024.0;

pub const ALLOWED_IMAGE_TYPES: [&str; 4] = ["image/jpeg", "image/png", "image/gif", "image/webp"];
pub const ALLOWED_VIDEO_TYPES: [&str; 3] = ["video/mp4", "video/webm", "video/quicktime"];
pub const ALLOWED_AUDIO_TYPES: [&str; 5] = [
    "audio/mpeg",
    "audio/ogg",
    "audio/wav",
    "audio/webm",
    "audio/mp4",
];
pub const ALLOWED_DOCUMENT_TYPES: [&str; 3] = ["application/pdf", "text/plain", "text/csv"];

/// The signatures a type must carry: every `(offset, bytes)`.
fn signatures(mime: &str) -> Option<&'static [(usize, &'static [u8])]> {
    Some(match mime {
        "image/jpeg" => &[(0, &[0xff, 0xd8, 0xff])],
        "image/png" => &[(0, &[0x89, 0x50, 0x4e, 0x47])],
        "image/gif" => &[(0, &[0x47, 0x49, 0x46, 0x38])],
        // RIFF....WEBP
        "image/webp" => &[
            (0, &[0x52, 0x49, 0x46, 0x46]),
            (8, &[0x57, 0x45, 0x42, 0x50]),
        ],
        "video/mp4" => &[(4, &[0x66, 0x74, 0x79, 0x70])],
        "application/pdf" => &[(0, &[0x25, 0x50, 0x44, 0x46])],
        _ => return None,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaValidationResult {
    pub valid: bool,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DownloadedMedia {
    pub data: Vec<u8>,
    pub mime_type: String,
    pub size: f64,
}

pub fn normalize_mime_type(mime_type: Option<&str>) -> Option<String> {
    let trimmed = to_lower_case(trim(mime_type?));
    let first = trim(trimmed.split(';').next().unwrap_or_default());
    (!first.is_empty()).then(|| first.to_owned())
}

/// Validates a media attachment's MIME type and size. `attachment_type` is `input.type`.
pub fn validate_media_attachment(
    mime_type: Option<&str>,
    size: Option<f64>,
    attachment_type: &str,
) -> MediaValidationResult {
    let refuse = |reason: String| MediaValidationResult {
        valid: false,
        reason: Some(reason),
    };
    let Some(mime) = normalize_mime_type(mime_type) else {
        return refuse("Missing MIME type".to_owned());
    };
    let Some(size) = size else {
        return refuse("Missing file size".to_owned());
    };
    let mime = mime.as_str();
    let known = [
        &ALLOWED_IMAGE_TYPES[..],
        &ALLOWED_VIDEO_TYPES,
        &ALLOWED_AUDIO_TYPES,
        &ALLOWED_DOCUMENT_TYPES,
    ];
    if !known.iter().any(|types| types.contains(&mime)) {
        return refuse(format!("Unsupported media type: {mime}"));
    }
    let max = max_size(attachment_type, mime);
    if size > max {
        let megabytes = |n: f64| number_to_string(round(n / (1024.0 * 1024.0)));
        return refuse(format!(
            "File size {}MB exceeds {}MB limit",
            megabytes(size),
            megabytes(max)
        ));
    }
    MediaValidationResult {
        valid: true,
        reason: None,
    }
}

fn max_size(attachment_type: &str, mime: &str) -> f64 {
    if attachment_type == "video" || ALLOWED_VIDEO_TYPES.contains(&mime) {
        MAX_VIDEO_SIZE
    } else if attachment_type == "audio" || ALLOWED_AUDIO_TYPES.contains(&mime) {
        MAX_AUDIO_SIZE
    } else if attachment_type == "document" || ALLOWED_DOCUMENT_TYPES.contains(&mime) {
        MAX_DOCUMENT_SIZE
    } else {
        MAX_IMAGE_SIZE
    }
}

/// Whether the bytes carry the claimed type's signature; true for a type with none. The error
/// is the `TypeError` of a name the original's table inherits from `Object`.
pub fn validate_magic_bytes(data: &[u8], mime_type: &str) -> Result<bool, Thrown> {
    if data.is_empty() {
        return Ok(false);
    }
    let mime = normalize_mime_type(Some(mime_type)).unwrap_or_else(|| mime_type.to_owned());
    if mime == "constructor" || mime == "__proto__" {
        return Err(Thrown::type_error("signatures.every is not a function"));
    }
    Ok(signatures(&mime).is_none_or(|all| {
        all.iter()
            .all(|(offset, bytes)| data.get(*offset..offset + bytes.len()) == Some(bytes))
    }))
}

/// A base64 `ImageSource`.
pub fn to_base64_image_source(data: &[u8], mime_type: &str) -> ImageSource {
    ImageSource::Base64 {
        media_type: normalize_mime_type(Some(mime_type)).unwrap_or_else(|| mime_type.to_owned()),
        data: basic_base64(data),
    }
}

/// Hosts media is fetched from over plain http too.
const ALLOWED_HOSTS: [&str; 4] = [
    "api.telegram.org",
    "files.slack.com",
    "cdn.discordapp.com",
    "media.discordapp.net",
];

/// The text-only half of the SSRF check: what a name resolves to is checked by
/// [`download_media`].
pub fn is_url_safe_to_fetch(url: &str) -> bool {
    let Some(parsed) = parse_url(url, None) else {
        return false;
    };
    if parsed.protocol != "http:" && parsed.protocol != "https:" {
        return false;
    }
    // A trailing dot is the same name to DNS.
    let lower = to_lower_case(&parsed.hostname);
    let hostname = lower.trim_end_matches('.');
    let literal = normalize_ip_literal(hostname);
    if hostname.is_empty()
        || hostname == "localhost"
        || hostname.ends_with(".localhost")
        || hostname.starts_with('[')
        || literal.is_some_and(|literal| is_forbidden_address(&literal))
        || hostname == "metadata.google.internal"
    {
        return false;
    }
    ALLOWED_HOSTS.contains(&hostname) || parsed.protocol == "https:"
}

const DOWNLOAD_MAX_BYTES: f64 = MAX_VIDEO_SIZE;
const DOWNLOAD_TIMEOUT_MS: f64 = 30_000.0;

/// Strips the token of a Telegram-style bot URL.
fn sanitize_url_for_log(url: &str) -> String {
    let mut from = 0;
    while let Some(found) = url.get(from..).and_then(|rest| rest.find("/bot")) {
        let at = from + found;
        let after = url.get(at + 4..).unwrap_or_default();
        if let Some(end) = after.find('/').filter(|end| *end > 0) {
            let head = url.get(..at).unwrap_or_default();
            let tail = after.get(end + 1..).unwrap_or_default();
            return format!("{head}/bot****/{tail}");
        }
        from = at + 1;
    }
    url.to_owned()
}

/// What the original reaches by import: the pinned transport and `dns.lookup`.
#[derive(Clone)]
pub struct MediaNet {
    pub transport: Rc<dyn PinnedTransport>,
    /// `None` is the system's resolver.
    pub resolver: Option<TargetResolver>,
}

fn warn(message: &str, url: &str, more: Option<(&str, Value)>) -> Result<(), Thrown> {
    let mut meta = Meta::new();
    meta.insert("url", url);
    if let Some((key, value)) = more {
        meta.insert(key, value);
    }
    get_logger()
        .map_err(|e| Thrown::error(e.to_string()))?
        .warn(message, Some(meta))
        .map_err(|e| Thrown::named("RangeError", e.message))
}

/// Why a download ended early.
enum Failed {
    Forbidden,
    Other(String),
}

impl From<Thrown> for Failed {
    fn from(thrown: Thrown) -> Self {
        Failed::Other(thrown.to_string())
    }
}

/// Downloads media from a URL. `None` on failure.
pub async fn download_media(
    net: MediaNet,
    url: String,
    headers: Option<Vec<(String, String)>>,
) -> Result<Option<DownloadedMedia>, Thrown> {
    get_logger().map_err(|e| Thrown::error(e.to_string()))?;
    let safe_url = sanitize_url_for_log(&url);

    if !is_url_safe_to_fetch(&url) {
        warn("Media download blocked — unsafe URL", &safe_url, None)?;
        return Ok(None);
    }

    let mut dispose: Option<Dispose> = None;
    let mut body: Option<Rc<dyn ResponseBody>> = None;
    // The deadline covers the body too.
    let controller = AbortController::new();
    let timeout = {
        let controller = controller.clone();
        set_timeout(DOWNLOAD_TIMEOUT_MS, move || {
            controller.abort(AbortReason::Aborted);
        })
    };
    let outcome = async {
        let headers = headers.map(|headers| {
            let mut record = Object::new();
            for (name, value) in headers {
                record.insert(name.as_str(), value.as_str());
            }
            record
        });
        let fetched = start(fetch_with_policy(
            net.transport,
            url.clone(),
            FetchWithPolicyOptions {
                signal: Some(controller.signal().clone()),
                headers,
                max_redirects: Some(0.0),
                resolver: net.resolver,
                ..FetchWithPolicyOptions::default()
            },
        ))
        .await
        .map_err(|error| match error {
            FetchError::Forbidden(_) => Failed::Forbidden,
            FetchError::Thrown(error) => Failed::Other(error.message),
        })?;
        dispose = Some(fetched.dispose);
        body.clone_from(&fetched.response.body);
        let status = fetched.response.status;
        if !(200.0..=299.0).contains(&status) {
            warn(
                "Media download failed",
                &safe_url,
                Some(("status", status.into())),
            )?;
            return Ok(None);
        }

        let response_headers = fetched.response.headers;
        if let Some(raw) = response_headers.get("content-length") {
            let length = parse_int(&raw, 10);
            if !length.is_nan() && length > DOWNLOAD_MAX_BYTES {
                warn(
                    "Media too large",
                    &safe_url,
                    Some(("contentLength", length.into())),
                )?;
                return Ok(None);
            }
        }

        // The transport's own response, whose stream is read here.
        let reader = fetched
            .response
            .source
            .and_then(|source| source.downcast::<Response>().ok())
            .and_then(|response| response.body.clone());
        let mut data = Vec::new();
        let mut total = 0.0;
        match reader {
            None => {
                // No stream: `arrayBuffer()` of a response without a body.
                sb_rt::yield_now().await;
            }
            Some(reader) => {
                while let Some(chunk) = reader.read().await? {
                    total += chunk.len() as f64;
                    if total > DOWNLOAD_MAX_BYTES {
                        drop(reader.cancel());
                        warn(
                            "Media download aborted — size limit exceeded during streaming",
                            &safe_url,
                            Some(("totalSize", total.into())),
                        )?;
                        return Ok(None);
                    }
                    data.extend_from_slice(&chunk);
                }
            }
        }
        let mime_type = response_headers.get("content-type").map_or_else(
            || "application/octet-stream".to_owned(),
            |kind| trim(kind.split(';').next().unwrap_or_default()).to_owned(),
        );
        let size = data.len() as f64;
        Ok(Some(DownloadedMedia {
            data,
            mime_type,
            size,
        }))
    }
    .await;

    let outcome = match outcome {
        Ok(downloaded) => Ok(downloaded),
        Err(Failed::Forbidden) => warn(
            "Media download blocked — URL resolves to an internal address",
            &safe_url,
            None,
        )
        .map(|()| None),
        Err(Failed::Other(message)) => warn(
            "Media download error",
            &safe_url,
            Some(("error", message.into())),
        )
        .map(|()| None),
    };
    timeout.clear();
    // An unread body keeps the pinned agent's request open; release it first.
    start(discard_body(body)).await;
    match dispose {
        Some(dispose) => start(dispose.dispose()).await,
        None => sb_rt::yield_now().await,
    }
    outcome
}

/// Whether the type can be sent to LLM vision APIs.
pub fn is_vision_compatible(mime_type: &str) -> bool {
    let mime = normalize_mime_type(Some(mime_type)).unwrap_or_else(|| mime_type.to_owned());
    ALLOWED_IMAGE_TYPES.contains(&mime.as_str())
}

/// `image`, `video`, `audio` or `document`.
pub fn mime_to_attachment_type(mime_type: Option<&str>) -> &'static str {
    match normalize_mime_type(mime_type) {
        Some(mime) if mime.starts_with("image/") => "image",
        Some(mime) if mime.starts_with("video/") => "video",
        Some(mime) if mime.starts_with("audio/") => "audio",
        _ => "document",
    }
}
