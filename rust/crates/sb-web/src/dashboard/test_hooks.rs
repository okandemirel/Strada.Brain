//! For the tests and the replays only: a server on a loopback port that hands every request
//! to one closure, as the dashboard server hands a request to its route handlers.

use std::rc::Rc;

use crate::channels::web::transport::http::{Exchange, ListenError, Server};

/// A server on `127.0.0.1` and a free port. An upgrade request is dropped.
pub fn serve(handler: Rc<dyn Fn(Exchange)>) -> Result<Server, ListenError> {
    Server::listen(0, "127.0.0.1", handler, Rc::new(|_, _, _, _| {}))
}

thread_local! {
    static CLOCK: std::cell::Cell<Option<f64>> = const { std::cell::Cell::new(None) };
}

/// Sets the `Date.now()` of the routes that limit by time, on this thread.
pub fn set_clock(now: Option<f64>) {
    CLOCK.set(now);
}

pub(super) fn clock() -> Option<f64> {
    CLOCK.get()
}
