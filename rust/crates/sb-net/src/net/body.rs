//! `Response` and its body stream.

use std::cell::Cell;
use std::future::Future;
use std::rc::Rc;

use sb_rt::{Task, start};

use crate::net::headers::Headers;
use crate::net::thrown::Thrown;

/// What a `ReadableStreamDefaultReader` does.
pub trait BodyStream {
    /// The next chunk; `None` once it is done.
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>>;
    fn cancel(&self) -> Task<Result<(), Thrown>>;
}

/// `response.body`. Clones are the same stream.
#[derive(Clone)]
pub struct Body {
    stream: Rc<dyn BodyStream>,
    used: Rc<Cell<bool>>,
}

impl Body {
    pub fn new(stream: Rc<dyn BodyStream>) -> Self {
        Self {
            stream,
            used: Rc::default(),
        }
    }

    /// `reader.read()`.
    pub fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        self.used.set(true);
        self.stream.read()
    }

    /// `body.cancel()` and `reader.cancel()`.
    pub fn cancel(&self) -> Task<Result<(), Thrown>> {
        self.used.set(true);
        self.stream.cancel()
    }

    /// Takes the whole body, which can be done once.
    fn consume(&self) -> Result<Rc<dyn BodyStream>, Thrown> {
        if self.used.replace(true) {
            return Err(Thrown::type_error(
                "Body is unusable: Body has already been read",
            ));
        }
        Ok(self.stream.clone())
    }
}

/// A `Response`.
#[derive(Clone)]
pub struct Response {
    pub status: f64,
    pub status_text: String,
    pub headers: Headers,
    /// `None` for a status with no body.
    pub body: Option<Body>,
    /// Empty on a response made in the program.
    pub url: String,
    pub redirected: bool,
}

impl Response {
    /// `new Response(body, { status, headers })`.
    pub fn new(status: f64, headers: Headers, body: Option<Rc<dyn BodyStream>>) -> Self {
        Self {
            status,
            status_text: String::new(),
            headers,
            body: body.map(Body::new),
            url: String::new(),
            redirected: false,
        }
    }

    pub fn ok(&self) -> bool {
        (200.0..=299.0).contains(&self.status)
    }

    /// `response.arrayBuffer()`.
    pub fn array_buffer(&self) -> Task<Result<Vec<u8>, Thrown>> {
        start(read_all(self.body.clone()))
    }

    /// `response.text()`: UTF-8 with the byte order mark cut, by undici and then by its
    /// `TextDecoder`, so that two of them go.
    pub fn text(&self) -> Task<Result<String, Thrown>> {
        let bytes = read_all(self.body.clone());
        start(async move {
            let bytes = bytes.await?;
            let mark = b"\xef\xbb\xbf";
            let bytes = bytes.strip_prefix(mark).unwrap_or(&bytes);
            let bytes = bytes.strip_prefix(mark).unwrap_or(bytes);
            Ok(String::from_utf8_lossy(bytes).into_owned())
        })
    }
}

/// The whole body; the body counts as used from the call.
fn read_all(body: Option<Body>) -> impl Future<Output = Result<Vec<u8>, Thrown>> {
    let stream = body.map(|body| body.consume());
    async move {
        let mut all = Vec::new();
        if let Some(stream) = stream.transpose()? {
            while let Some(chunk) = stream.read().await? {
                all.extend_from_slice(&chunk);
            }
        }
        Ok(all)
    }
}
