//! The body that gives the provider's permit back when it is read out, cancelled, errs or is
//! dropped unread.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_rt::{Task, start};

use super::limiter::Semaphore;
use crate::net::headers::byte_string;
use crate::net::{Body, BodyStream, Response, Thrown};

type Chunk = Result<Option<Vec<u8>>, Thrown>;

/// The permit, released once.
pub(super) struct Permit {
    semaphore: Rc<Semaphore>,
    held: Cell<bool>,
}

impl Permit {
    pub(super) fn new(semaphore: Rc<Semaphore>) -> Rc<Self> {
        Rc::new(Self {
            semaphore,
            held: Cell::new(true),
        })
    }

    pub(super) fn release(&self) {
        if self.held.replace(false) {
            self.semaphore.release();
        }
    }
}

#[derive(Default)]
struct State {
    /// The chunk the stream read ahead.
    queued: RefCell<Option<Task<Chunk>>>,
    cancelled: Cell<bool>,
    errored: RefCell<Option<Thrown>>,
}

/// The `ReadableStream` over the original body: it reads one chunk ahead, as a stream with the
/// default strategy does, so the end is seen as soon as the last chunk is taken.
struct Monitored {
    upstream: Body,
    permit: Rc<Permit>,
    state: Rc<State>,
}

/// One `pull`.
fn pull(upstream: &Body, permit: &Rc<Permit>, state: &Rc<State>) -> Task<Chunk> {
    let (reading, permit, state) = (upstream.read(), permit.clone(), state.clone());
    start(async move {
        let chunk = reading.await;
        match &chunk {
            Ok(Some(_)) => {}
            Ok(None) => permit.release(),
            Err(error) => {
                permit.release();
                *state.errored.borrow_mut() = Some(error.clone());
            }
        }
        chunk
    })
}

impl BodyStream for Monitored {
    fn read(&self) -> Task<Chunk> {
        if self.state.cancelled.get() {
            let done = Task::pending();
            done.settle(Ok(None));
            return done;
        }
        let queued = self.state.queued.borrow_mut().take();
        let next = queued.unwrap_or_else(|| pull(&self.upstream, &self.permit, &self.state));
        let (upstream, permit, state) = (
            self.upstream.clone(),
            self.permit.clone(),
            self.state.clone(),
        );
        let read_ahead = move |chunk: &Chunk| {
            let ahead = state.queued.borrow().is_none() && !state.cancelled.get();
            if ahead && matches!(chunk, Ok(Some(_))) {
                let following = pull(&upstream, &permit, &state);
                *state.queued.borrow_mut() = Some(following);
            }
        };
        // A chunk already read ahead is the reader's at once.
        if let Some(chunk) = next.peek() {
            read_ahead(&chunk);
            return next;
        }
        start(async move {
            let chunk = next.await;
            read_ahead(&chunk);
            chunk
        })
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        let errored = self.state.errored.borrow().clone();
        let closed = errored.is_some() || self.state.cancelled.replace(true);
        if !closed {
            self.permit.release();
            self.state.queued.borrow_mut().take();
            return self.upstream.cancel();
        }
        let done = Task::pending();
        done.settle(errored.map_or(Ok(()), Err));
        done
    }
}

/// The safety net for a body its caller walked away from.
impl Drop for Monitored {
    fn drop(&mut self) {
        if self.permit.held.get() {
            self.permit.release();
            // Already closed or errored upstream: nothing is left to free.
            let _ = self.upstream.cancel();
        }
    }
}

/// `attachReleaseOnBodyClose`: the response again, over the monitored body.
pub(super) fn attach_release_on_body_close(
    response: Response,
    body: Body,
    permit: Rc<Permit>,
) -> Result<Response, Thrown> {
    let state = Rc::new(State::default());
    let first = pull(&body, &permit, &state);
    *state.queued.borrow_mut() = Some(first);
    let monitored = Monitored {
        upstream: body,
        permit,
        state,
    };
    // What `new Response(body, init)` refuses, once the stream has begun to read.
    byte_string(&response.status_text)?;
    if !(200.0..=599.0).contains(&response.status) {
        return Err(Thrown::named(
            "RangeError",
            "init[\"status\"] must be in the range of 200 to 599, inclusive.",
        ));
    }
    if response
        .status_text
        .contains(|c: char| c.is_ascii_control() && c != '\t')
    {
        return Err(Thrown::type_error("Invalid statusText"));
    }
    Ok(Response {
        status: response.status,
        status_text: response.status_text,
        headers: response.headers.normalised(),
        body: Some(Body::new(Rc::new(monitored))),
        url: String::new(),
        redirected: false,
    })
}
