//! `src/utils/media-processor.test.ts`. The original stubs undici's `fetch` and `dns.lookup`;
//! here the pinned transport and the resolver are handed in.

#![allow(clippy::unwrap_used)]

mod stub;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::types::index::ImageSource;
use sb_net::net::{BodyStream, Headers, Response, Thrown};
use sb_net::utils::media_processor::{
    DownloadedMedia, MAX_VIDEO_SIZE, MediaNet, MediaValidationResult, download_media,
    is_url_safe_to_fetch, is_vision_compatible, to_base64_image_source, validate_magic_bytes,
    validate_media_attachment,
};
use sb_rt::{Task, date_now, sleep, start};
use sb_security::security::browser_security::{
    DispatchAgent, FetchRequest, FetchResponse, PinnedLookup, PinnedTransport, ResolvedAddress,
    TargetResolver,
};
use stub::{Stream, on_fake_timers, settled};

// ── validateMediaAttachment ────────────────────────────────────────────────

fn validate(mime: &str, size: f64, kind: &str) -> MediaValidationResult {
    validate_media_attachment(Some(mime), Some(size), kind)
}

const MB: f64 = 1024.0 * 1024.0;

#[test]
fn accepts_valid_jpeg_image_under_size_limit() {
    assert!(validate("image/jpeg", MB, "image").valid);
}

#[test]
fn accepts_valid_png_image() {
    assert!(validate("image/png", 5.0 * MB, "image").valid);
}

#[test]
fn accepts_valid_webp_image() {
    assert!(validate("image/webp", 1024.0, "image").valid);
}

#[test]
fn accepts_valid_gif_image() {
    assert!(validate("image/gif", 2.0 * MB, "image").valid);
}

#[test]
fn rejects_image_exceeding_20mb_limit() {
    let result = validate("image/jpeg", 25.0 * MB, "image");
    assert!(!result.valid);
    assert!(result.reason.unwrap().contains("size"));
}

#[test]
fn rejects_video_exceeding_50mb_limit() {
    let result = validate("video/mp4", 60.0 * MB, "video");
    assert!(!result.valid);
    assert!(result.reason.unwrap().contains("size"));
}

#[test]
fn rejects_unknown_mime_type() {
    let result = validate("application/x-executable", 1024.0, "file");
    assert!(!result.valid);
    assert!(result.reason.unwrap().contains("type"));
}

#[test]
fn rejects_when_mime_type_is_missing() {
    assert!(!validate_media_attachment(None, Some(1024.0), "image").valid);
}

#[test]
fn rejects_when_size_is_missing() {
    assert!(!validate_media_attachment(Some("image/jpeg"), None, "image").valid);
}

#[test]
fn accepts_valid_audio_types() {
    for mime in [
        "audio/mpeg",
        "audio/ogg",
        "audio/wav",
        "audio/webm",
        "audio/mp4",
    ] {
        assert!(validate(mime, MB, "audio").valid, "{mime}");
    }
}

#[test]
fn accepts_codec_qualified_audio_mime_types_by_normalizing_them() {
    assert!(validate("audio/webm;codecs=opus", MB, "audio").valid);
}

#[test]
fn accepts_valid_document_types() {
    for mime in ["application/pdf", "text/plain", "text/csv"] {
        assert!(validate(mime, 1024.0, "document").valid, "{mime}");
    }
}

#[test]
fn accepts_video_at_exactly_50mb() {
    assert!(validate("video/mp4", MAX_VIDEO_SIZE, "video").valid);
}

// ── toBase64ImageSource ────────────────────────────────────────────────────

#[test]
fn converts_buffer_to_base64_image_source() {
    let ImageSource::Base64 { media_type, data } =
        to_base64_image_source(b"fake-image-data", "image/jpeg")
    else {
        unreachable!("base64");
    };
    assert_eq!(media_type, "image/jpeg");
    assert_eq!(data, "ZmFrZS1pbWFnZS1kYXRh");
}

#[test]
fn handles_png_media_type() {
    let source = to_base64_image_source(&[0x89, 0x50, 0x4e, 0x47], "image/png");
    assert!(matches!(source, ImageSource::Base64 { media_type, .. } if media_type == "image/png"));
}

// ── validateMagicBytes ─────────────────────────────────────────────────────

fn magic(data: &[u8], mime: &str) -> bool {
    validate_magic_bytes(data, mime).unwrap()
}

#[test]
fn validates_jpeg_magic_bytes() {
    assert!(magic(&[0xff, 0xd8, 0xff, 0xe0, 0x00], "image/jpeg"));
}

#[test]
fn validates_png_magic_bytes() {
    assert!(magic(
        &[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a],
        "image/png"
    ));
}

#[test]
fn validates_gif_magic_bytes() {
    assert!(magic(&[0x47, 0x49, 0x46, 0x38], "image/gif"));
}

#[test]
fn validates_webp_magic_bytes() {
    assert!(magic(b"RIFF\0\0\0\0WEBP", "image/webp"));
}

#[test]
fn validates_mp4_magic_bytes() {
    assert!(magic(b"\0\0\0\x20ftyp", "video/mp4"));
}

#[test]
fn validates_pdf_magic_bytes() {
    assert!(magic(b"%PDF-", "application/pdf"));
}

#[test]
fn rejects_mismatched_magic_bytes() {
    assert!(!magic(&[0x89, 0x50, 0x4e, 0x47], "image/jpeg"));
}

#[test]
fn returns_true_for_unknown_mime_types_no_magic_bytes_to_check() {
    assert!(magic(&[0, 0, 0, 0], "audio/mpeg"));
}

#[test]
fn returns_false_for_empty_buffer() {
    assert!(!magic(&[], "image/jpeg"));
}

// ── downloadMedia ──────────────────────────────────────────────────────────

#[derive(Clone, Default)]
struct Reply {
    status: u16,
    headers: Vec<(&'static str, String)>,
    /// `None` rejects, as a network error does.
    body: Option<Body>,
}

#[derive(Clone)]
enum Body {
    Bytes(Vec<u8>),
    /// Sends these, then nothing until the request's signal aborts.
    Stalls(Vec<u8>),
}

/// A body the request's signal errors, as undici's does.
struct Stalling {
    first: RefCell<Option<Vec<u8>>>,
    waiting: Task<Result<Option<Vec<u8>>, Thrown>>,
}

impl BodyStream for Stalling {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        match self.first.borrow_mut().take() {
            Some(chunk) => settled(Ok(Some(chunk))),
            None => self.waiting.clone(),
        }
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        settled(Ok(()))
    }
}

struct Agent;

impl DispatchAgent for Agent {
    fn close(&self) -> Task<Result<(), AppError>> {
        settled(Ok(()))
    }

    fn destroy(&self) -> Task<Result<(), AppError>> {
        settled(Ok(()))
    }
}

#[derive(Default)]
struct Transport {
    reply: Reply,
    agents: RefCell<u32>,
    /// The `redirect` of each request.
    calls: RefCell<Vec<&'static str>>,
}

impl PinnedTransport for Transport {
    fn agent(&self, _lookup: PinnedLookup) -> Rc<dyn DispatchAgent> {
        *self.agents.borrow_mut() += 1;
        Rc::new(Agent)
    }

    fn fetch(&self, _url: &str, request: FetchRequest) -> Task<Result<FetchResponse, AppError>> {
        self.calls.borrow_mut().push(request.redirect);
        let Some(body) = self.reply.body.clone() else {
            return settled(Err(AppError::new("Network error")));
        };
        let stream: Rc<dyn BodyStream> = match body {
            Body::Bytes(bytes) => Stream::of(&[&bytes]),
            Body::Stalls(first) => {
                let waiting = Task::pending();
                let failing = waiting.clone();
                request.signal.unwrap().add_listener(move |_| {
                    failing.settle(Err(Thrown::named(
                        "AbortError",
                        "This operation was aborted",
                    )));
                    Ok(())
                });
                Rc::new(Stalling {
                    first: RefCell::new(Some(first)),
                    waiting,
                })
            }
        };
        let init: Vec<(String, String)> = self
            .reply
            .headers
            .iter()
            .map(|(n, v)| ((*n).to_owned(), v.clone()))
            .collect();
        let response = Response::new(
            f64::from(self.reply.status),
            Headers::from_init(&init).unwrap(),
            Some(stream),
        );
        settled(Ok(FetchResponse {
            status: response.status,
            headers: Rc::new(response.headers.clone()),
            body: None,
            source: Some(Rc::new(response)),
        }))
    }
}

/// `evil.example` is inside; every other name is public.
fn resolver(looked: Rc<RefCell<Vec<String>>>) -> TargetResolver {
    Rc::new(move |host: &str| {
        looked.borrow_mut().push(host.to_owned());
        let address = if host == "evil.example" {
            "10.0.0.5"
        } else {
            "93.184.216.34"
        };
        settled(Ok(vec![ResolvedAddress {
            address: address.to_owned(),
            family: 4,
        }]))
    })
}

struct World {
    transport: Rc<Transport>,
    looked: Rc<RefCell<Vec<String>>>,
}

impl World {
    fn new(reply: Reply) -> Self {
        Self {
            transport: Rc::new(Transport {
                reply,
                ..Transport::default()
            }),
            looked: Rc::default(),
        }
    }

    fn download(&self, url: &str) -> Task<Result<Option<DownloadedMedia>, Thrown>> {
        let net = MediaNet {
            transport: self.transport.clone(),
            resolver: Some(resolver(self.looked.clone())),
        };
        start(download_media(net, url.to_owned(), None))
    }
}

const JPEG: [u8; 5] = [0xff, 0xd8, 0xff, 0xe0, 0x00];

fn jpeg(status: u16, length: usize, body: Body) -> Reply {
    Reply {
        status,
        headers: vec![
            ("content-type", "image/jpeg".to_owned()),
            ("content-length", length.to_string()),
        ],
        body: Some(body),
    }
}

#[test]
fn downloads_and_returns_buffer_with_metadata() {
    on_fake_timers(async {
        let world = World::new(jpeg(200, 5, Body::Bytes(JPEG.to_vec())));
        let got = world.download("https://example.com/photo.jpg").await;
        let got = got.unwrap().unwrap();
        assert_eq!(got.mime_type, "image/jpeg");
        assert_eq!(got.size, 5.0);
        assert_eq!(got.data, JPEG);
    });
}

#[test]
fn returns_null_for_non_ok_response() {
    on_fake_timers(async {
        let world = World::new(jpeg(404, 0, Body::Bytes(Vec::new())));
        let got = world.download("https://example.com/missing.jpg").await;
        assert!(got.unwrap().is_none());
    });
}

#[test]
fn returns_null_when_content_length_exceeds_50mb_cap() {
    on_fake_timers(async {
        let world = World::new(jpeg(200, 60 * 1024 * 1024, Body::Bytes(JPEG.to_vec())));
        let got = world.download("https://example.com/huge.jpg").await;
        assert!(got.unwrap().is_none());
    });
}

#[test]
fn returns_null_on_fetch_error() {
    on_fake_timers(async {
        let world = World::new(Reply::default());
        let got = world.download("https://example.com/photo.jpg").await;
        assert!(got.unwrap().is_none());
    });
}

#[test]
fn refuses_a_dns_name_that_resolves_to_an_internal_address_without_connecting() {
    on_fake_timers(async {
        let world = World::new(jpeg(200, 5, Body::Bytes(JPEG.to_vec())));
        let got = world.download("https://evil.example/photo.jpg").await;
        assert!(got.unwrap().is_none());
        assert_eq!(*world.looked.borrow(), ["evil.example"]);
        assert!(world.transport.calls.borrow().is_empty());
    });
}

#[test]
fn gives_up_on_a_body_that_stalls_after_the_headers_once_the_30_s_download_deadline_passes() {
    on_fake_timers(async {
        let reply = Reply {
            status: 200,
            headers: vec![("content-type", "image/jpeg".to_owned())],
            body: Some(Body::Stalls(vec![0xff, 0xd8, 0xff])),
        };
        let world = World::new(reply);
        let started = date_now();
        let outcome = world.download("https://example.com/stall.jpg");
        sleep(20_000.0).await;
        assert!(!outcome.is_settled());
        sleep(15_000.0).await;
        assert!(outcome.peek().unwrap().unwrap().is_none());
        assert!(date_now() - started >= 30_000.0);
    });
}

#[test]
fn connects_through_a_pinned_dispatcher_and_still_refuses_redirects() {
    on_fake_timers(async {
        let reply = Reply {
            status: 302,
            headers: vec![("location", "http://127.0.0.1/".to_owned())],
            body: Some(Body::Bytes(Vec::new())),
        };
        let world = World::new(reply);
        let got = world.download("https://example.com/photo.jpg").await;
        assert!(got.unwrap().is_none());
        assert_eq!(*world.transport.calls.borrow(), ["manual"]);
        assert_eq!(*world.transport.agents.borrow(), 1);
    });
}

// ── isUrlSafeToFetch, isVisionCompatible ───────────────────────────────────

#[test]
fn refuses_s() {
    for url in [
        "https://localhost./x",
        "https://foo.localhost/",
        "https://metadata.google.internal./",
        "https://100.100.100.100/",
        "https://192.0.0.1/",
        "https://198.18.0.1/",
        "https://127.0.0.1/",
        "https://2130706433/",
        "https://10.1.2.3/",
    ] {
        assert!(!is_url_safe_to_fetch(url), "{url}");
    }
}

#[test]
fn still_allows_public_https_hosts_and_the_known_media_hosts() {
    assert!(is_url_safe_to_fetch("https://example.com/photo.jpg"));
    assert!(is_url_safe_to_fetch(
        "http://api.telegram.org/file/bot123/photo.jpg"
    ));
    assert!(is_url_safe_to_fetch("https://8.8.8.8/photo.jpg"));
    assert!(!is_url_safe_to_fetch("http://example.com/photo.jpg"));
}

#[test]
fn returns_true_for_image_mime_types() {
    for mime in ["image/jpeg", "image/png", "image/gif", "image/webp"] {
        assert!(is_vision_compatible(mime), "{mime}");
    }
}

#[test]
fn returns_false_for_non_image_mime_types() {
    for mime in ["video/mp4", "audio/mpeg", "application/pdf"] {
        assert!(!is_vision_compatible(mime), "{mime}");
    }
}
