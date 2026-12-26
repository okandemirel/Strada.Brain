//! What the original's tests reach through a mock socket, a mock request or a private member.

use super::super::transport::http::Server;
use super::WebChannel;

/// A second listener that serves a channel without moving its configured or bound port.
pub struct TestListener(Server);

impl TestListener {
    pub fn port(&self) -> u16 {
        self.0.port()
    }

    pub async fn close(&self) {
        self.0.close().await;
    }
}

impl WebChannel {
    /// `attachmentStore.linkScopeKey()`.
    pub fn test_link_scope_key(&self) -> Result<Vec<u8>, sb_sqlite::DbError> {
        self.0.attachment_store.link_scope_key()
    }

    /// The server's request and upgrade handlers on a free loopback port, without `connect`.
    pub fn test_listener(&self) -> TestListener {
        let channel = self.clone();
        let upgraded = self.clone();
        TestListener(
            Server::listen(
                0,
                "127.0.0.1",
                std::rc::Rc::new(move |exchange| channel.clone().serve(exchange)),
                std::rc::Rc::new(move |request, sock, head, guard| {
                    upgraded.upgrade(request, &sock, head, guard);
                }),
            )
            .expect("a loopback port"),
        )
    }

    /// A listener whose every request goes to `proxyToDashboard`, past `handleHttp`'s gates.
    pub fn test_proxy_listener(&self) -> TestListener {
        let channel = self.clone();
        TestListener(
            Server::listen(
                0,
                "127.0.0.1",
                std::rc::Rc::new(move |exchange| channel.clone().serve_proxy_only(exchange)),
                std::rc::Rc::new(|_, _, _, _| {}),
            )
            .expect("a loopback port"),
        )
    }
}
