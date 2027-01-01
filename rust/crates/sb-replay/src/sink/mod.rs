//! The local provider sink: an HTTP server on loopback that answers as a model provider would,
//! from a script or from a rule, and keeps every request it was sent.

mod http;
mod script;

use std::io::{self, Read};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How long a connection may say nothing before it is given up.
const PATIENCE: Duration = Duration::from_secs(30);

pub use script::{Exchange, cassette, script};

/// A request as it arrived.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    /// Path and query.
    pub target: String,
    /// Names in lower case, in the order they were sent. A byte is a character (latin1), as
    /// Node reads a header.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Whether the responder had an answer for it.
    pub scripted: bool,
    /// Why it was not answered as a request: it could not be read to its end, or the
    /// responder panicked. What was read of it until then is in the other fields.
    pub rejected: Option<String>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Clone, Debug)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Body,
}

#[derive(Clone, Debug)]
pub enum Body {
    /// Sent with its length.
    Whole(Vec<u8>),
    /// A stream: each piece is a chunk of its own, flushed before the next.
    Stream(Vec<Vec<u8>>),
    /// A stream the server drops: the pieces, then the connection closes with no end.
    Broken(Vec<Vec<u8>>),
    /// A stream with a silence of so many milliseconds before each piece.
    Paced(Vec<(u64, Vec<u8>)>),
    /// No answer: the connection closes before a byte is sent.
    Nothing,
}

impl Reply {
    pub fn json(status: u16, body: &str) -> Reply {
        Reply {
            status,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: Body::Whole(body.as_bytes().to_vec()),
        }
    }

    /// Server-sent events, one piece per chunk.
    pub fn events<const N: usize>(pieces: [&str; N]) -> Reply {
        Reply {
            status: 200,
            headers: vec![("content-type".to_owned(), "text/event-stream".to_owned())],
            body: Body::Stream(pieces.iter().map(|p| p.as_bytes().to_vec()).collect()),
        }
    }
}

/// What answers a request; `None` is a request nobody expected.
pub type Responder = Box<dyn FnMut(&Request) -> Option<Reply> + Send>;

/// The place of a connection in the log, taken when it was accepted.
enum Slot {
    /// Still being read.
    Waiting,
    /// Closed, or given up, before it asked anything.
    Nothing,
    Asked(Box<Request>),
}

struct State {
    responder: Responder,
    log: Vec<Slot>,
    /// Which log the slots belong to: it changes when the log is emptied.
    generation: u64,
}

/// A connection being served, from its accept to its end.
struct Serving(Arc<AtomicUsize>);

impl Drop for Serving {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Sink {
    address: SocketAddr,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    serving: Arc<AtomicUsize>,
    accepting: Option<JoinHandle<()>>,
    patience: Duration,
}

impl Sink {
    /// Listens on a free loopback port until dropped.
    pub fn start(responder: Responder) -> io::Result<Sink> {
        Sink::start_patient(responder, PATIENCE)
    }

    /// As [`Sink::start`], giving up a silent connection after `patience`.
    pub fn start_patient(responder: Responder, patience: Duration) -> io::Result<Sink> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        let state = Arc::new(Mutex::new(State {
            responder,
            log: Vec::new(),
            generation: 0,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let serving = Arc::new(AtomicUsize::new(0));
        let (shared, stopping) = (Arc::clone(&state), Arc::clone(&stop));
        let counted = Arc::clone(&serving);
        let accepting = std::thread::Builder::new()
            .name("sb-sink".to_owned())
            .spawn(move || {
                for stream in listener.incoming() {
                    if stopping.load(Ordering::SeqCst) {
                        return;
                    }
                    let Ok(stream) = stream else { continue };
                    let shared = Arc::clone(&shared);
                    // Here, on the one thread that accepts, so that the log is in the order
                    // the connections were made, however long each takes to say its request.
                    let place = {
                        let mut state = lock(&shared);
                        state.log.push(Slot::Waiting);
                        (state.generation, state.log.len() - 1)
                    };
                    counted.fetch_add(1, Ordering::SeqCst);
                    let one = Serving(Arc::clone(&counted));
                    std::thread::spawn(move || {
                        let _one = one;
                        // A client that goes away without its answer is its own business.
                        let _ = serve(stream, &shared, place, patience);
                    });
                }
            })?;
        Ok(Sink {
            address,
            state,
            stop,
            serving,
            accepting: Some(accepting),
            patience,
        })
    }

    /// `http://127.0.0.1:<port>`.
    pub fn origin(&self) -> String {
        format!("http://{}", self.address)
    }

    /// The requests read to their end so far, which stay for [`Sink::take`].
    pub fn peek(&self) -> Vec<Request> {
        lock(&self.state)
            .log
            .iter()
            .filter_map(|slot| match slot {
                Slot::Asked(request) => Some((**request).clone()),
                _ => None,
            })
            .collect()
    }

    /// The requests since the last take, in the order their connections were made. One sent by
    /// a process that did not wait for its answer is among them, and so is one that could not
    /// be read (see [`Request::rejected`]).
    pub fn take(&self) -> Vec<Request> {
        self.settle();
        let mut state = lock(&self.state);
        state.generation += 1;
        std::mem::take(&mut state.log)
            .into_iter()
            .filter_map(|slot| match slot {
                Slot::Asked(request) => Some(*request),
                Slot::Nothing => None,
                Slot::Waiting => Some(Request {
                    rejected: Some(UNFINISHED.to_owned()),
                    ..Request::default()
                }),
            })
            .collect()
    }

    /// Waits until everything that had connected has been served.
    fn settle(&self) {
        // Connections are accepted in the order they were made: once one of its own has been
        // served to the end, all before it have been accepted.
        if let Ok(mut mine) = TcpStream::connect(self.address) {
            let _ = mine.shutdown(Shutdown::Write);
            let _ = mine.read(&mut [0]);
        }
        // Past the read timeout of a connection nothing is coming. The second more is for the
        // thread that waited that long to write down what it has.
        let limit = self.patience + Duration::from_secs(1);
        let started = Instant::now();
        while self.serving.load(Ordering::SeqCst) > 0 && started.elapsed() < limit {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// A new script on the same port, with an empty log.
    pub fn reset(&self, responder: Responder) {
        self.settle();
        let mut state = lock(&self.state);
        state.responder = responder;
        state.log.clear();
        state.generation += 1;
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the accept loop.
        if TcpStream::connect(self.address).is_ok()
            && let Some(accepting) = self.accepting.take()
        {
            let _ = accepting.join();
        }
    }
}

const UNFINISHED: &str = "not finished";

/// What stopped the reading of a request. A silence is named the same on every system.
fn why(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => UNFINISHED.to_owned(),
        io::ErrorKind::UnexpectedEof => "cut off".to_owned(),
        _ => error.to_string(),
    }
}

/// One request and its answer: every answer closes its connection.
fn serve(
    stream: TcpStream,
    state: &Mutex<State>,
    (generation, place): (u64, usize),
    patience: Duration,
) -> io::Result<()> {
    stream.set_read_timeout(Some(patience))?;
    stream.set_nodelay(true)?;
    let mut request = Request::default();
    let read = http::read_request(&stream, &mut request);
    let reply = {
        let mut state = lock(state);
        // The log this connection had its place in was emptied: it is nobody's now, and must
        // not use up an answer of the script that came after.
        let current = state.generation == generation;
        let asked = match read {
            Ok(false) => None,
            Ok(true) => Some(None),
            Err(error) => Some(Some(why(&error))),
        };
        let Some(rejected) = asked else {
            if current && let Some(slot) = state.log.get_mut(place) {
                *slot = Slot::Nothing;
            }
            return Ok(());
        };
        request.rejected = rejected;
        let mut reply = None;
        if current && request.rejected.is_none() {
            match catch_unwind(AssertUnwindSafe(|| (state.responder)(&request))) {
                Ok(answer) => reply = answer,
                Err(_) => request.rejected = Some("the responder panicked".to_owned()),
            }
        }
        request.scripted = reply.is_some();
        if current && let Some(slot) = state.log.get_mut(place) {
            *slot = Slot::Asked(Box::new(request));
        }
        reply
    };
    let reply = reply.unwrap_or_else(|| {
        Reply::json(
            599,
            r#"{"error":{"message":"sb-replay: unscripted request"}}"#,
        )
    });
    http::write_reply(&stream, &reply)
}
