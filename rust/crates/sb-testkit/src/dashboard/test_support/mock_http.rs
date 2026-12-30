//! `dashboard/test-support/mock-http.ts`: request and response stand-ins for route handlers.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::{Object, Value, parse_js};
use sb_js::{JsError, JsString};
use sb_rt::{Event, NodeEmitter, next_tick, set_immediate, start};
use sb_security::security::host_validation::HostRefusalResponse;

use crate::error::TestkitError;
use crate::spy::Spy;

/// What `writeHead` and `end` left.
#[derive(Default)]
struct Written {
    status_code: Cell<u16>,
    headers: RefCell<Object>,
    body: RefCell<JsString>,
}

/// The mock `ServerResponse`. The two spies do the writing: a reprogrammed one writes nothing.
pub struct MockRes {
    written: Rc<Written>,
    pub write_head: Spy<(u16, Option<Object>), ()>,
    pub end: Spy<Option<JsString>, ()>,
}

impl MockRes {
    pub fn status_code(&self) -> u16 {
        self.written.status_code.get()
    }

    pub fn headers(&self) -> Object {
        self.written.headers.borrow().clone()
    }

    pub fn body(&self) -> JsString {
        self.written.body.borrow().clone()
    }

    pub fn write_head(&self, status: u16, headers: Option<Object>) {
        self.write_head.call((status, headers));
    }

    pub fn end(&self, data: Option<&JsString>) {
        self.end.call(data.cloned());
    }
}

pub fn create_mock_res() -> Rc<MockRes> {
    let written = Rc::<Written>::default();
    let (head, body) = (written.clone(), written.clone());
    Rc::new(MockRes {
        written,
        write_head: Spy::new(move |(status, headers): &(u16, Option<Object>)| {
            head.status_code.set(*status);
            if let Some(headers) = headers {
                let mut own = head.headers.borrow_mut();
                for (name, value) in headers.iter() {
                    own.insert(name.clone(), value.clone());
                }
            }
        }),
        // An empty text leaves the body as it was.
        end: Spy::new(move |data: &Option<JsString>| {
            if let Some(data) = data.as_ref().filter(|data| !data.is_empty()) {
                body.body.borrow_mut().clone_from(data);
            }
        }),
    })
}

/// The refusal of a Host, which a listener writes through this seam: give it `&mut &*res`.
impl HostRefusalResponse for &MockRes {
    fn write_head(&mut self, status: u16, headers: Object) {
        MockRes::write_head(self, status, Some(headers));
    }

    fn end(&mut self, body: String) {
        MockRes::end(self, Some(&body.into()));
    }
}

/// `responseJson`: the body as JSON; the error is the `SyntaxError`'s.
pub fn response_json(res: &MockRes) -> Result<Value, JsError> {
    parse_js(&res.body())
}

/// One event of a request's stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReqEvent {
    Data(Vec<u8>),
    End,
    /// Never emitted here; a test emits it itself.
    Error(String),
}

impl Event for ReqEvent {
    fn name(&self) -> &'static str {
        match self {
            Self::Data(_) => "data",
            Self::End => "end",
            Self::Error(_) => "error",
        }
    }
}

/// The mock `IncomingMessage`: `data`, `end` and `error` events, and for [`create_stream_req`] a
/// stream that is read chunk by chunk.
pub struct MockReq {
    /// The listeners of `data`, `end` and `error`; a test may emit on it itself.
    pub events: NodeEmitter<ReqEvent>,
    /// `destroy`, where the mock has one: only a chunked request does.
    pub destroy: Option<Spy<(), ()>>,
    /// `socket.remoteAddress` of a stream request.
    pub remote_address: Option<String>,
    /// `headers` of a stream request, which starts empty.
    pub headers: RefCell<Object>,
    /// What `for await` has still to read.
    pending: RefCell<Option<Vec<u8>>>,
}

fn request(destroy: bool, remote_address: Option<&str>, pending: Option<Vec<u8>>) -> Rc<MockReq> {
    Rc::new(MockReq {
        events: NodeEmitter::new(),
        destroy: destroy.then(|| Spy::new(|_| ())),
        remote_address: remote_address.map(str::to_owned),
        headers: RefCell::default(),
        pending: RefCell::new(pending),
    })
}

/// Emits the chunks and the end on the next tick, so that listeners can attach first.
fn deliver(req: &Rc<MockReq>, chunks: Vec<Vec<u8>>) {
    let req = req.clone();
    drop(start(async move {
        next_tick().await;
        // A listener that throws stops the delivery, and the throw is uncaught.
        let events = chunks
            .into_iter()
            .map(ReqEvent::Data)
            .chain([ReqEvent::End]);
        for event in events {
            if let Err(thrown) = req.events.emit(&event) {
                sb_rt::uncaught(thrown);
                return;
            }
        }
    }));
}

/// A request whose body, if any, arrives as one `data` event and `end`.
pub fn create_mock_req(body: Option<&str>) -> Rc<MockReq> {
    let req = request(false, None, None);
    if let Some(body) = body {
        deliver(&req, vec![body.as_bytes().to_vec()]);
    }
    req
}

/// A request whose body arrives in the chunks given, as a socket cuts it.
pub fn create_chunked_req(chunks: Vec<Vec<u8>>) -> Rc<MockReq> {
    let req = request(true, None, None);
    deliver(&req, chunks);
    req
}

/// `text` as UTF-8, cut one byte into the first occurrence of each of `characters`.
pub fn split_inside_characters(
    text: &str,
    characters: &[&str],
) -> Result<Vec<Vec<u8>>, TestkitError> {
    let bytes = text.as_bytes();
    let mut cuts = Vec::with_capacity(characters.len());
    for character in characters {
        let needle = character.as_bytes();
        let at = (needle.len() >= 2)
            .then(|| bytes.windows(needle.len()).position(|part| part == needle))
            .flatten()
            .ok_or_else(|| TestkitError::NotMultiByte((*character).to_owned()))?;
        cuts.push(at + 1);
    }
    cuts.sort_unstable();
    let mut chunks = Vec::with_capacity(cuts.len() + 1);
    let mut from = 0;
    for cut in cuts.into_iter().chain([bytes.len()]) {
        chunks.push(bytes.get(from..cut).unwrap_or_default().to_vec());
        from = cut;
    }
    Ok(chunks)
}

/// A request for a handler that reads the body itself, with a socket and empty headers.
/// `remote_address` is `None` for the parameter's default.
pub fn create_stream_req(body: &str, remote_address: Option<&str>) -> Rc<MockReq> {
    request(
        false,
        Some(remote_address.unwrap_or("127.0.0.1")),
        Some(body.as_bytes().to_vec()),
    )
}

impl MockReq {
    /// The next chunk of `for await (const chunk of req)`; `None` at the end.
    pub async fn next_chunk(&self) -> Result<Option<Vec<u8>>, AppError> {
        let chunk = self.pending.borrow_mut().take();
        set_immediate().await;
        Ok(chunk)
    }
}

/// `flushAsync`: one turn of the macrotask queue.
pub async fn flush_async() {
    set_immediate().await;
}

/// `waitForResponse`: until `end` was called, for at most 50 turns.
pub async fn wait_for_response(res: &MockRes) {
    for _ in 0..50 {
        if res.end.call_count() > 0 {
            break;
        }
        start(flush_async()).await;
    }
}
