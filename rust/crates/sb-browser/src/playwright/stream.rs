//! The stream of a download, `ReadableStreamImpl` of the JS client.

use std::cell::Cell;
use std::rc::Rc;

use sb_js::json::Object;
use sb_rt::{Task, Thrown, detach};

use super::connection::{Connection, Node};
use super::protocol::{bytes_at, object};
use crate::agents::tools::browser_automation::{ByteStream, Reply};

const CHUNK_SIZE: f64 = 1024.0 * 1024.0;

pub(super) struct DownloadStream {
    connection: Rc<Connection>,
    node: Rc<Node>,
    destroyed: Rc<Cell<bool>>,
}

impl DownloadStream {
    pub(super) fn new(connection: Rc<Connection>, node: Rc<Node>) -> Self {
        Self {
            connection,
            node,
            destroyed: Rc::default(),
        }
    }
}

fn destroy(connection: &Connection, node: &Node, destroyed: &Cell<bool>) {
    if !destroyed.replace(true) {
        connection.call(node, "stream.close", "close", Object::new());
    }
}

impl ByteStream for DownloadStream {
    /// A read that fails is an unhandled rejection, and the reader is told nothing: `_read` is an
    /// `async` method, whose promise the stream does not look at.
    fn read(&self) -> Reply<Option<Vec<u8>>> {
        let params = object([("size", CHUNK_SIZE.into())]);
        let answer = self
            .connection
            .call(&self.node, "stream.read", "read", params);
        let (connection, node) = (self.connection.clone(), self.node.clone());
        let destroyed = self.destroyed.clone();
        let next = Task::pending();
        let settle = next.clone();
        detach("stream.read", async move {
            let answer = answer.await.map_err(|e| Thrown(e.error.message))?;
            let bytes = bytes_at(&answer, "binary").map_err(|e| Thrown(e.message))?;
            if bytes.is_empty() {
                destroy(&connection, &node, &destroyed);
                settle.settle(Ok(None));
            } else {
                settle.settle(Ok(Some(bytes)));
            }
            Ok(())
        });
        next
    }
}

impl Drop for DownloadStream {
    fn drop(&mut self) {
        destroy(&self.connection, &self.node, &self.destroyed);
    }
}
