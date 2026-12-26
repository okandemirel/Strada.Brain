//! What the original's tests reach through a mock socket, a mock request or a private member.

use sb_security::channels::web::web_identity_store::WebIdentityStore;

use super::super::identity_issue_limiter::IdentityIssueLimiter;
use super::super::transport::http::{Request, Server};
use super::super::web_attachment_store::WebAttachmentStore;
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
    /// `server.address().address`, once connected.
    pub fn test_bound_address(&self) -> Option<std::net::IpAddr> {
        self.0.server.borrow().as_ref().map(Server::address)
    }

    /// `identityStore`.
    pub fn test_identity_store(&self) -> &WebIdentityStore {
        &self.0.identity_store
    }

    /// `clients.has(chatId)`.
    pub fn test_has_client(&self, chat_id: &str) -> bool {
        self.0.clients.borrow().contains_key(chat_id)
    }

    /// `identityIssueLimiter = limiter`.
    pub fn test_set_identity_issue_limiter(&self, limiter: IdentityIssueLimiter) {
        *self.0.identity_issue_limiter.borrow_mut() = limiter;
    }

    /// `profileByChat.get(chatId)`.
    pub fn test_profile_by_chat(&self, chat_id: &str) -> Option<String> {
        let key = chat_id.to_owned();
        self.0.profile_by_chat.borrow_mut().get(&key).cloned()
    }

    /// `clients.get(chatId)?.profileId`.
    pub fn test_client_profile(&self, chat_id: &str) -> Option<String> {
        let clients = self.0.clients.borrow();
        clients
            .get(chat_id)
            .map(|client| client.profile_id.borrow().clone())
    }

    /// `attachmentStore`.
    pub fn test_attachment_store(&self) -> &WebAttachmentStore {
        &self.0.attachment_store
    }

    /// `clients.set(id, client)` with the entry of the live chat `chat_id`.
    pub fn test_rename_client(&self, chat_id: &str, id: &str) {
        let client = self.0.clients.borrow_mut().remove(chat_id);
        if let Some(client) = client {
            self.0.clients.borrow_mut().insert(id.to_owned(), client);
        }
    }

    /// `recentlyDisconnected.set(chatId, …)`.
    pub fn test_add_recently_disconnected(&self, chat_id: &str) {
        self.0.recently_disconnected.borrow_mut().insert(
            chat_id.to_owned(),
            super::RecentlyDisconnected {
                disconnected_at: sb_rt::date_now(),
                reconnect_token: String::new(),
                profile_id: String::new(),
                msg_count: 0.0,
                window_start: 0.0,
            },
        );
    }

    /// `wsHeartbeatTick()`.
    pub fn test_heartbeat_tick(&self) {
        self.ws_heartbeat_tick();
    }

    /// `pendingConfirmations.size`.
    pub fn test_pending_confirmations(&self) -> usize {
        self.0.pending_confirmations.borrow().len()
    }

    /// `settledConfirmations`: its size, and the chat and option of `confirm_id`.
    pub fn test_settled_confirmations(
        &self,
        confirm_id: &str,
    ) -> (usize, Option<(String, String)>) {
        let settled = self.0.settled_confirmations.borrow();
        let entry = settled
            .get(confirm_id)
            .map(|e| (e.chat_id.clone(), e.option.to_string_lossy()));
        (settled.len(), entry)
    }

    /// `pendingDelivery.get(chatId)`, each frame as JSON text.
    pub fn test_pending_delivery(&self, chat_id: &str) -> Option<Vec<String>> {
        let pending = self.0.pending_delivery.borrow();
        let frames = pending.get(chat_id)?;
        Some(
            frames
                .iter()
                .map(|frame| sb_js::json::stringify(frame).unwrap_or_default())
                .collect(),
        )
    }

    /// `WebChannel.MAX_PENDING_DELIVERY_FRAMES`.
    pub fn test_max_pending_delivery_frames() -> usize {
        super::delivery::MAX_PENDING_DELIVERY_FRAMES
    }

    /// `recentlyDisconnected.size`.
    pub fn test_recently_disconnected(&self) -> usize {
        self.0.recently_disconnected.borrow().len()
    }

    /// `streamChatIds.has(streamId)`.
    pub fn test_has_stream(&self, stream_id: &str) -> bool {
        self.0.stream_chat_ids.borrow().contains_key(stream_id)
    }

    /// `attachmentStore.linkScopeKey()`.
    pub fn test_link_scope_key(&self) -> Result<Vec<u8>, sb_sqlite::DbError> {
        self.0.attachment_store.link_scope_key()
    }

    /// The server's request and upgrade handlers on a free loopback port, without `connect`.
    pub fn test_listener(&self) -> TestListener {
        self.listener_as(None)
    }

    /// `handleWsConnection(ws, address)`: a listener whose sockets come from `address`.
    pub fn test_listener_from(&self, address: &str) -> TestListener {
        self.listener_as(Some(address.to_owned()))
    }

    fn listener_as(&self, address: Option<String>) -> TestListener {
        let channel = self.clone();
        let upgraded = self.clone();
        TestListener(
            Server::listen(
                0,
                "127.0.0.1",
                std::rc::Rc::new(move |exchange| channel.clone().serve(exchange)),
                std::rc::Rc::new(move |mut request: Request, sock, head, guard| {
                    if let Some(address) = &address {
                        request.remote_address = Some(address.clone());
                    }
                    upgraded.upgrade(request, &sock, head, guard);
                }),
            )
            .expect("a loopback port"),
        )
    }

    /// `monitorFrameVisibleTo(origin, profileId)`.
    pub fn test_monitor_frame_visible(&self, origin: &str, profile_id: &str) -> bool {
        self.monitor_frame_visible_to(Some(&origin.into()), profile_id, None)
    }

    /// `instanceFacts().shared`.
    pub fn test_instance_shared(&self) -> bool {
        self.instance_facts().shared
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
