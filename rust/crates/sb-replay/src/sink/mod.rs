//! The local provider sink: an HTTP server on loopback that answers as a model provider would,
//! from a script or from a rule, and keeps every request it was sent.

mod http;
mod script;

use std::io::{self, Read};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const PATIENCE: Duration = Duration::from_secs(30);

pub use script::{Exchange, cassette, script};

/// A request as it arrived.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    /// Path and query.
    pub target: String,
    /// Names in lower case, in the order they were sent.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Whether the responder had an answer for it.
    pub scripted: bool,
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

struct State {
    responder: Responder,
    log: Vec<Request>,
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
}

impl Sink {
    /// Listens on a free loopback port until dropped.
    pub fn start(responder: Responder) -> io::Result<Sink> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        let state = Arc::new(Mutex::new(State {
            responder,
            log: Vec::new(),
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
                    counted.fetch_add(1, Ordering::SeqCst);
                    let one = Serving(Arc::clone(&counted));
                    std::thread::spawn(move || {
                        let _one = one;
                        // A client that goes away mid-request is its own business.
                        let _ = serve(stream, &shared);
                    });
                }
            })?;
        Ok(Sink {
            address,
            state,
            stop,
            serving,
            accepting: Some(accepting),
        })
    }

    /// `http://127.0.0.1:<port>`.
    pub fn origin(&self) -> String {
        format!("http://{}", self.address)
    }

    /// The requests since the last take, in the order they arrived. One sent by a process that
    /// did not wait for its answer is among them.
    pub fn take(&self) -> Vec<Request> {
        self.settle();
        std::mem::take(&mut lock(&self.state).log)
    }

    /// Waits until everything that had connected has been served.
    fn settle(&self) {
        // Connections are accepted in the order they were made: once one of its own has been
        // served to the end, all before it have been accepted.
        if let Ok(mut mine) = TcpStream::connect(self.address) {
            let _ = mine.shutdown(Shutdown::Write);
            let _ = mine.read(&mut [0]);
        }
        // Past the read timeout of a connection nothing is coming.
        let started = Instant::now();
        while self.serving.load(Ordering::SeqCst) > 0 && started.elapsed() < PATIENCE {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// A new script on the same port, with an empty log.
    pub fn reset(&self, responder: Responder) {
        self.settle();
        let mut state = lock(&self.state);
        state.responder = responder;
        state.log.clear();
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

/// One request and its answer: every answer closes its connection.
fn serve(stream: TcpStream, state: &Mutex<State>) -> io::Result<()> {
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_nodelay(true)?;
    let Some(mut request) = http::read_request(&stream)? else {
        return Ok(());
    };
    let reply = {
        let mut state = lock(state);
        let reply = (state.responder)(&request);
        request.scripted = reply.is_some();
        state.log.push(request);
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
