//! The HTTP server object that both of this unit's servers make when they start and drop when
//! they stop, and the ticks `node:http` takes in between.

use std::cell::{Cell, RefCell};

use sb_rt::{Task, next_tick};

use crate::channels::web::transport::http::{ListenError, Server};

#[derive(Default)]
pub(super) enum Listener {
    #[default]
    Closed,
    /// Made, and listening to nothing: not yet, or never when `listen` failed.
    Silent,
    Up(Server),
}

#[derive(Default)]
pub(super) struct Slot {
    listener: RefCell<Listener>,
    /// Which start holds the slot; a stop ends its hold.
    holder: Cell<u64>,
}

impl Slot {
    pub fn is_closed(&self) -> bool {
        matches!(*self.listener.borrow(), Listener::Closed)
    }

    /// The server, while it listens.
    pub fn server(&self) -> Option<Server> {
        match &*self.listener.borrow() {
            Listener::Up(server) => Some(server.clone()),
            _ => None,
        }
    }

    pub fn take(&self) -> Listener {
        self.holder.set(self.holder.get() + 1);
        self.listener.take()
    }

    /// `createServer()` and `server.listen()` up to `listening`: one tick for the lookup of the
    /// address, then `bind`, then one for the event. Stopped before that, it never settles.
    pub async fn listen(
        &self,
        bind: impl FnOnce() -> Result<Server, ListenError>,
    ) -> Result<(), ListenError> {
        let mine = self.holder.get() + 1;
        self.holder.set(mine);
        *self.listener.borrow_mut() = Listener::Silent;
        next_tick().await;
        self.held(mine).await;
        let server = bind()?;
        *self.listener.borrow_mut() = Listener::Up(server);
        next_tick().await;
        self.held(mine).await;
        Ok(())
    }

    async fn held(&self, mine: u64) {
        if self.holder.get() != mine {
            Task::<()>::pending().await;
        }
    }
}

/// `server.close(resolve)` and `server.closeAllConnections()`: the `close` event is a tick away
/// where no connection is left to wait for.
pub(super) async fn close(listener: Listener) {
    if let Listener::Up(server) = listener {
        let closed = server.close();
        server.close_all_connections();
        if !closed.is_settled() {
            closed.await;
            return;
        }
    }
    next_tick().await;
}
