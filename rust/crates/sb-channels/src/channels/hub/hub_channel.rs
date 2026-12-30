//! `channels/hub/hub-channel.ts`: several channel adapters behind the daemon's one channel
//! slot. Incoming messages reach the one handler; outgoing calls go to the member that owns the
//! chat id: the recorded one, else the one that claims the id's shape, else the first.

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashSet;
use std::future::{Future, poll_fn};
use std::pin::pin;
use std::rc::Rc;
use std::task::Poll;

use hashlink::LinkedHashMap;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive, IChannelReceiver,
    IChannelRichMessaging, IChannelSender, IChannelStreaming, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{
    Channel, IChannelAdapter, InstanceStanding, PostSetupBootstrapHandler, TaskOwnerResolver,
    WorkspaceBusEmitter,
};
use sb_contracts::channels::channel_messages_interface::Attachment;
use sb_contracts::learning::feedback::response_attribution::ResponseFeedbackPort;
use sb_contracts::tasks::command_handler::ChatCaller;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::number::number_to_string;
use sb_log::{Meta, MetaValue, get_logger_safe};
use sb_rt::{all, date_now, start, yield_now};

use super::owner_store::HubOwnerStore;

/// A binding unused this long is forgotten.
const OWNER_TTL_MS: f64 = 90.0 * 24.0 * 60.0 * 60.0 * 1000.0;
/// At most this many are kept, least recently used dropped first.
const MAX_OWNERS: usize = 10_000;
/// A binding in use is persisted again at most this often.
const OWNER_TOUCH_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;

/// A call a member may or may not have: `None` when it has no such method.
pub type Optional<'a, T = ()> = Option<LocalFuture<'a, Result<T, AppError>>>;

/// The optional surface a member may expose; the hub asks for each method by itself.
pub trait HubMember: IChannelAdapter {
    fn markdown_delivered<'a>(
        &'a self,
        chat_id: &'a str,
        markdown: &'a JsString,
    ) -> Optional<'a, bool> {
        let _ = (chat_id, markdown);
        None
    }
    fn typing_indicator<'a>(&'a self, chat_id: &'a str) -> Optional<'a> {
        let _ = chat_id;
        None
    }
    fn typing_stop(&self, chat_id: &str) {
        let _ = chat_id;
    }
    fn attachment<'a>(&'a self, chat_id: &'a str, attachment: Attachment) -> Optional<'a> {
        let _ = (chat_id, attachment);
        None
    }
    fn stream_start<'a>(&'a self, chat_id: &'a str) -> Optional<'a, Option<String>> {
        let _ = chat_id;
        None
    }
    fn stream_update<'a>(
        &'a self,
        chat_id: &'a str,
        stream_id: &'a str,
        accumulated_text: &'a JsString,
    ) -> Optional<'a> {
        let _ = (chat_id, stream_id, accumulated_text);
        None
    }
    fn stream_finalize<'a>(
        &'a self,
        chat_id: &'a str,
        stream_id: &'a str,
        final_text: &'a JsString,
    ) -> Optional<'a> {
        let _ = (chat_id, stream_id, final_text);
        None
    }
    fn edit_message<'a>(
        &'a self,
        chat_id: &'a str,
        message_id: &'a str,
        new_content: &'a JsString,
    ) -> Optional<'a> {
        let _ = (chat_id, message_id, new_content);
        None
    }
    fn broadcast_raw(&self, message: &JsString) {
        let _ = message;
    }
    fn broadcast_build_status<'a>(&'a self) -> Optional<'a> {
        None
    }
    fn set_build_status_provider(&self, provider: Rc<dyn Any>) {
        let _ = provider;
    }
}

/// `ownerStore` of the options.
pub enum OwnerStoreOption {
    /// Left out: the hub opens `<strada home>/hub-owners.db` and closes it itself.
    Default,
    /// `null`: in memory only.
    None,
    Given(Rc<HubOwnerStore>),
}

struct OwnerEntry {
    member: String,
    touched_at: f64,
}

#[derive(Default)]
struct State {
    /// Chat id → member name, least recently used first.
    owners: LinkedHashMap<String, OwnerEntry>,
    unowned_warned: HashSet<String>,
    handler: Option<MessageHandler>,
}

struct Inner {
    name: String,
    members: Vec<Rc<dyn HubMember>>,
    owner_store: Option<Rc<HubOwnerStore>>,
    owns_owner_store: bool,
    state: RefCell<State>,
}

/// A handle: clones are the same hub.
#[derive(Clone)]
pub struct HubChannel(Rc<Inner>);

/// `await promise` as the last thing an `async` function does: it goes on one tick after the
/// promise settles.
async fn awaited<T>(promise: impl Future<Output = T>) -> T {
    let value = promise.await;
    yield_now().await;
    value
}

/// `return promise` from an `async` function: a promise that has already settled is adopted two
/// ticks later, one that is pending settles the function's one tick after itself.
async fn returned<T>(promise: impl Future<Output = T>) -> T {
    let mut promise = pin!(promise);
    let settled = poll_fn(|cx| {
        Poll::Ready(match promise.as_mut().poll(cx) {
            Poll::Ready(value) => Some(value),
            Poll::Pending => None,
        })
    })
    .await;
    let value = match settled {
        Some(value) => {
            yield_now().await;
            value
        }
        None => promise.await,
    };
    yield_now().await;
    value
}

fn coded(message: String, code: &str) -> AppError {
    let mut error = AppError::new(message);
    error.name = "AppError".to_owned();
    error.code = Some(code.to_owned());
    error
}

fn warn(message: &str, meta: impl IntoIterator<Item = (&'static str, MetaValue)>) {
    let meta: Meta = meta.into_iter().collect();
    // A log call never fails its caller.
    let _ = get_logger_safe().warn(message, Some(meta));
}

impl HubChannel {
    pub fn new(
        members: Vec<Rc<dyn HubMember>>,
        owner_store: OwnerStoreOption,
    ) -> Result<Self, AppError> {
        if members.len() < 2 {
            return Err(coded(
                "A channel hub needs at least two member channels".to_owned(),
                "HUB_TOO_FEW_MEMBERS",
            ));
        }
        let name = members
            .iter()
            .map(|m| m.name())
            .collect::<Vec<_>>()
            .join("+");
        let owns_owner_store = matches!(owner_store, OwnerStoreOption::Default);
        let owner_store = match owner_store {
            OwnerStoreOption::Default => {
                Some(Rc::new(HubOwnerStore::new(HubOwnerStore::default_path())))
            }
            OwnerStoreOption::None => None,
            OwnerStoreOption::Given(store) => Some(store),
        };
        let mut state = State::default();
        if let Some(store) = &owner_store {
            let now = date_now();
            store.prune(now - OWNER_TTL_MS, MAX_OWNERS as f64);
            for row in store.load_entries() {
                let entry = OwnerEntry {
                    member: row.channel_type,
                    touched_at: row.updated_at,
                };
                // A `Map` keeps a key where it first stood; the chat ids are unique rows.
                state.owners.insert(row.chat_id, entry);
            }
        }
        Ok(Self(Rc::new(Inner {
            name,
            members,
            owner_store,
            owns_owner_store,
            state: RefCell::new(state),
        })))
    }

    pub fn members(&self) -> &[Rc<dyn HubMember>] {
        &self.0.members
    }

    /// Name and health of each member.
    pub fn member_health(&self) -> Vec<(String, bool)> {
        self.0
            .members
            .iter()
            .map(|m| (m.name(), m.is_healthy()))
            .collect()
    }

    /// Binds a chat id to the member named by a task or goal row. Binds nothing and returns
    /// false when no member has that name.
    pub fn bind_owner_name(&self, chat_id: &str, channel_type: &str) -> bool {
        if self.member_named(Some(channel_type)).is_none() {
            return false;
        }
        if self.owner_name(chat_id).as_deref() != Some(channel_type) {
            self.record(chat_id, channel_type);
        }
        true
    }

    /// The recorded view of ownership, as a copy.
    pub fn owner_names(&self) -> Vec<(String, String)> {
        self.0
            .state
            .borrow()
            .owners
            .iter()
            .map(|(chat_id, entry)| (chat_id.clone(), entry.member.clone()))
            .collect()
    }

    /// The member name bound to a chat, touching the binding; one past its TTL is forgotten.
    fn owner_name(&self, chat_id: &str) -> Option<String> {
        let (member, persist) = {
            let mut state = self.0.state.borrow_mut();
            let touched_at = state.owners.get(chat_id)?.touched_at;
            let now = date_now();
            if now - touched_at > OWNER_TTL_MS {
                state.owners.remove(chat_id);
                return None;
            }
            let mut entry = state.owners.remove(chat_id)?;
            let persist = now - entry.touched_at > OWNER_TOUCH_MS;
            if persist {
                entry.touched_at = now;
            }
            let member = entry.member.clone();
            state.owners.insert(chat_id.to_owned(), entry);
            (member, persist)
        };
        if persist && let Some(store) = &self.0.owner_store {
            store.bind(chat_id, &member);
        }
        Some(member)
    }

    fn member_named(&self, name: Option<&str>) -> Option<Rc<dyn HubMember>> {
        let name = name?;
        self.0.members.iter().find(|m| m.name() == name).cloned()
    }

    fn record(&self, chat_id: &str, member_name: &str) {
        {
            let mut state = self.0.state.borrow_mut();
            state.owners.remove(chat_id);
            state.owners.insert(
                chat_id.to_owned(),
                OwnerEntry {
                    member: member_name.to_owned(),
                    touched_at: date_now(),
                },
            );
            while state.owners.len() > MAX_OWNERS {
                if state.owners.pop_front().is_none() {
                    break;
                }
            }
        }
        if let Some(store) = &self.0.owner_store {
            store.bind(chat_id, member_name);
        }
    }

    /// The member that owns a chat id.
    pub fn owner_of(&self, chat_id: &str) -> Rc<dyn HubMember> {
        let known = self.owner_name(chat_id);
        if let Some(member) = self.member_named(known.as_deref()) {
            return member;
        }
        // Not recorded: a recorded guess would outrank the first inbound.
        let claimant = self
            .0
            .members
            .iter()
            .find(|m| m.claims_chat_id(chat_id) == Some(true));
        if let Some(member) = claimant {
            return member.clone();
        }
        // The constructor refuses fewer than two members.
        let primary = self.0.members[0].clone();
        let first = self
            .0
            .state
            .borrow_mut()
            .unowned_warned
            .insert(chat_id.to_owned());
        if first {
            let names: Vec<String> = self.0.members.iter().map(|m| m.name()).collect();
            warn(
                "Hub: no member owns this chat id — routing to the primary channel",
                [
                    ("chatId", chat_id.into()),
                    ("primary", primary.name().into()),
                    ("members", names.into()),
                ],
            );
        }
        primary
    }

    pub fn claims(&self, chat_id: &str) -> bool {
        let known = self.owner_name(chat_id);
        self.member_named(known.as_deref()).is_some()
            || self
                .0
                .members
                .iter()
                .any(|m| m.claims_chat_id(chat_id) == Some(true))
    }

    /// Whether the member that owns this chat can put a question to it.
    pub fn can_request_confirmation(&self, chat_id: &str) -> bool {
        self.owner_of(chat_id).interactive().is_some()
    }

    /// `broadcastBuildStatus()`: every member that has it, settled.
    fn broadcast_build_statuses(&self) -> impl Future<Output = ()> + use<> {
        let members = self.0.members.clone();
        async move {
            let sends = members
                .into_iter()
                .map(|m| {
                    start(async move {
                        if let Some(sent) = m.broadcast_build_status() {
                            // Settled either way.
                            let _ = sent.await;
                        }
                    })
                })
                .collect();
            all::<()>(sends).await;
        }
    }

    fn connect_all(&self) -> impl Future<Output = Result<(), AppError>> + use<> {
        let members = self.0.members.clone();
        async move {
            let mut connected: Vec<Rc<dyn HubMember>> = Vec::new();
            for member in members {
                let attempt = {
                    let member = member.clone();
                    start(async move { member.connect().await })
                };
                match attempt.await {
                    Ok(()) => connected.push(member),
                    Err(error) => {
                        // One member failing must not leave the others half-alive.
                        settled_disconnects(connected).await;
                        return Err(coded(
                            format!(
                                "Channel \"{}\" failed to connect: {}",
                                member.name(),
                                error.message
                            ),
                            "HUB_MEMBER_CONNECT_FAILED",
                        ));
                    }
                }
            }
            Ok(())
        }
    }
}

/// `Promise.allSettled(members.map((m) => m.disconnect()))`.
async fn settled_disconnects(members: Vec<Rc<dyn HubMember>>) -> Vec<Result<(), AppError>> {
    let tasks: Vec<_> = members
        .into_iter()
        .map(|m| start(async move { m.disconnect().await }))
        .collect();
    if tasks.is_empty() {
        yield_now().await;
        return Vec::new();
    }
    all(tasks).await
}

#[async_trait::async_trait(?Send)]
impl IChannelCore for HubChannel {
    fn name(&self) -> String {
        self.0.name.clone()
    }

    async fn connect(&self) -> Result<(), AppError> {
        self.connect_all().await
    }

    async fn disconnect(&self) -> Result<(), AppError> {
        let results = settled_disconnects(self.0.members.clone()).await;
        for (member, result) in self.0.members.iter().zip(results) {
            if let Err(error) = result {
                warn(
                    "Hub member failed to disconnect",
                    [
                        ("member", member.name().into()),
                        ("error", error.message.into()),
                    ],
                );
            }
        }
        // A store the caller passed in is the caller's to close.
        if self.0.owns_owner_store
            && let Some(store) = &self.0.owner_store
        {
            store.close();
        }
        Ok(())
    }

    fn is_healthy(&self) -> bool {
        self.0.members.iter().all(|m| m.is_healthy())
    }
}

impl IChannelReceiver for HubChannel {
    fn on_message(&self, handler: MessageHandler) {
        self.0.state.borrow_mut().handler = Some(handler);
        for member in &self.0.members {
            // Weak: the member holds this closure and the hub holds the member.
            let hub = Rc::downgrade(&self.0);
            let name = member.name();
            let claims = Rc::downgrade(member);
            member.on_message(Rc::new(move |msg| {
                let (hub, name, member) = (hub.upgrade(), name.clone(), claims.upgrade());
                Box::pin(async move {
                    let (Some(inner), Some(member)) = (hub, member) else {
                        return Ok(());
                    };
                    let hub = HubChannel(inner);
                    // The first inbound binds; a later one replaces only an owner that is no
                    // longer configured or that disowns the id's shape.
                    let known = hub.owner_name(&msg.chat_id);
                    let replace = match hub.member_named(known.as_deref()) {
                        None => true,
                        Some(owner) => {
                            !Rc::ptr_eq(&owner, &member)
                                && owner.claims_chat_id(&msg.chat_id) == Some(false)
                        }
                    };
                    if replace {
                        hub.record(&msg.chat_id, &name);
                    }
                    let handler = hub.0.state.borrow().handler.clone();
                    match handler {
                        Some(handler) => start(handler(msg)).await,
                        None => {
                            yield_now().await;
                            Ok(())
                        }
                    }
                })
            }));
        }
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for HubChannel {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.owner_of(chat_id).send_text(chat_id, text).await
    }

    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.owner_of(chat_id)
            .send_markdown(chat_id, markdown, options)
            .await
    }

    fn send_system_message<'a>(
        &'a self,
        chat_id: &'a str,
        text: &'a JsString,
    ) -> Option<LocalFuture<'a, Result<(), AppError>>> {
        Some(Box::pin(async move {
            let owner = self.owner_of(chat_id);
            match owner.send_system_message(chat_id, text) {
                Some(sent) => returned(sent).await,
                None => returned(owner.send_text(chat_id, text)).await,
            }
        }))
    }

    fn bind_owner(&self, chat_id: &str, channel_type: &str) -> Option<Option<bool>> {
        Some(Some(self.bind_owner_name(chat_id, channel_type)))
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelRichMessaging for HubChannel {
    async fn send_typing_indicator(&self, chat_id: &str) -> Result<(), AppError> {
        let owner = self.owner_of(chat_id);
        match owner.typing_indicator(chat_id) {
            Some(sent) => awaited(sent).await,
            None => {
                yield_now().await;
                Ok(())
            }
        }
    }

    fn send_typing_stop(&self, chat_id: &str) {
        self.owner_of(chat_id).typing_stop(chat_id);
    }

    async fn send_attachment(&self, chat_id: &str, attachment: Attachment) -> Result<(), AppError> {
        let owner = self.owner_of(chat_id);
        if let Some(sent) = owner.attachment(chat_id, attachment.clone()) {
            return returned(sent).await;
        }
        let name = owner.name();
        let url = attachment.url.as_deref().filter(|url| !url.is_empty());
        let place = match (url, attachment.size) {
            (Some(url), _) => format!(" — {url}"),
            (None, Some(size)) => format!(
                " ({} bytes, not deliverable on {name})",
                number_to_string(size)
            ),
            (None, None) => format!(" (not deliverable on {name})"),
        };
        let line = JsString::from(
            format!(
                "📎 {}: {}{place}",
                attachment.r#type.as_str(),
                attachment.name
            )
            .as_str(),
        );
        awaited(owner.send_markdown(chat_id, &line, None)).await
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for HubChannel {
    async fn request_confirmation(&self, req: ConfirmationRequest) -> Result<JsString, AppError> {
        let owner = self.owner_of(&req.chat_id);
        match owner.interactive() {
            Some(interactive) => interactive.request_confirmation(req).await,
            None => Err(coded(
                format!("Channel \"{}\" cannot ask for confirmation", owner.name()),
                "HUB_MEMBER_NOT_INTERACTIVE",
            )),
        }
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelStreaming for HubChannel {
    async fn start_streaming_message(&self, chat_id: &str) -> Result<Option<String>, AppError> {
        let owner = self.owner_of(chat_id);
        match owner.stream_start(chat_id) {
            Some(started) => returned(started).await,
            None => Ok(None),
        }
    }

    async fn update_streaming_message(
        &self,
        chat_id: &str,
        stream_id: &str,
        accumulated_text: &JsString,
    ) -> Result<(), AppError> {
        let owner = self.owner_of(chat_id);
        match owner.stream_update(chat_id, stream_id, accumulated_text) {
            Some(updated) => awaited(updated).await,
            None => {
                yield_now().await;
                Ok(())
            }
        }
    }

    async fn finalize_streaming_message(
        &self,
        chat_id: &str,
        stream_id: &str,
        final_text: &JsString,
    ) -> Result<(), AppError> {
        let owner = self.owner_of(chat_id);
        match owner.stream_finalize(chat_id, stream_id, final_text) {
            Some(finalized) => returned(finalized).await,
            // Never started on this member; the text still has to reach the chat.
            None => awaited(owner.send_markdown(chat_id, final_text, None)).await,
        }
    }
}

impl Channel for HubChannel {
    fn can_request_confirmation(&self, chat_id: &str) -> Option<bool> {
        Some(HubChannel::can_request_confirmation(self, chat_id))
    }

    fn streaming(&self) -> Option<&dyn IChannelStreaming> {
        Some(self)
    }
    fn rich_messaging(&self) -> Option<&dyn IChannelRichMessaging> {
        Some(self)
    }
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        Some(self)
    }
}

impl IChannelAdapter for HubChannel {
    fn claims_chat_id(&self, chat_id: &str) -> Option<bool> {
        Some(self.claims(chat_id))
    }

    fn set_post_setup_bootstrap_handler(&self, handler: Option<PostSetupBootstrapHandler>) {
        for m in &self.0.members {
            m.set_post_setup_bootstrap_handler(handler.clone());
        }
    }

    fn set_task_owner_resolver(&self, resolver: TaskOwnerResolver) {
        for m in &self.0.members {
            m.set_task_owner_resolver(resolver.clone());
        }
    }

    fn set_workspace_bus_emitter(&self, emitter: Option<WorkspaceBusEmitter>) {
        for m in &self.0.members {
            m.set_workspace_bus_emitter(emitter.clone());
        }
    }

    fn set_feedback_handler(&self, port: Option<Rc<dyn ResponseFeedbackPort>>) {
        for m in &self.0.members {
            m.set_feedback_handler(port.clone());
        }
    }

    /// The member that issued the caller's identity answers for it.
    fn instance_standing_of(&self, caller: &ChatCaller) -> Option<InstanceStanding> {
        self.0
            .members
            .iter()
            .find_map(|m| m.instance_standing_of(caller))
    }
}

impl HubMember for HubChannel {
    /// Whether the markdown left or was only queued; a member that cannot tell is used as a
    /// plain send that succeeded.
    fn markdown_delivered<'a>(
        &'a self,
        chat_id: &'a str,
        markdown: &'a JsString,
    ) -> Optional<'a, bool> {
        Some(Box::pin(async move {
            let owner = self.owner_of(chat_id);
            if let Some(delivered) = owner.markdown_delivered(chat_id, markdown) {
                return returned(delivered).await;
            }
            awaited(owner.send_markdown(chat_id, markdown, None)).await?;
            Ok(true)
        }))
    }

    fn typing_indicator<'a>(&'a self, chat_id: &'a str) -> Optional<'a> {
        Some(self.send_typing_indicator(chat_id))
    }

    fn typing_stop(&self, chat_id: &str) {
        self.send_typing_stop(chat_id);
    }

    fn attachment<'a>(&'a self, chat_id: &'a str, attachment: Attachment) -> Optional<'a> {
        Some(self.send_attachment(chat_id, attachment))
    }

    fn stream_start<'a>(&'a self, chat_id: &'a str) -> Optional<'a, Option<String>> {
        Some(self.start_streaming_message(chat_id))
    }

    fn stream_update<'a>(
        &'a self,
        chat_id: &'a str,
        stream_id: &'a str,
        accumulated_text: &'a JsString,
    ) -> Optional<'a> {
        Some(self.update_streaming_message(chat_id, stream_id, accumulated_text))
    }

    fn stream_finalize<'a>(
        &'a self,
        chat_id: &'a str,
        stream_id: &'a str,
        final_text: &'a JsString,
    ) -> Optional<'a> {
        Some(self.finalize_streaming_message(chat_id, stream_id, final_text))
    }

    fn edit_message<'a>(
        &'a self,
        chat_id: &'a str,
        message_id: &'a str,
        new_content: &'a JsString,
    ) -> Optional<'a> {
        let owner = self.owner_of(chat_id);
        Some(Box::pin(async move {
            match owner.edit_message(chat_id, message_id, new_content) {
                Some(edited) => edited.await,
                None => Err(coded(
                    format!("Channel \"{}\" cannot edit messages", owner.name()),
                    "HUB_MEMBER_NO_EDIT",
                )),
            }
        }))
    }

    fn broadcast_raw(&self, message: &JsString) {
        for m in &self.0.members {
            m.broadcast_raw(message);
        }
    }

    fn broadcast_build_status<'a>(&'a self) -> Optional<'a> {
        Some(Box::pin(async move {
            self.broadcast_build_statuses().await;
            Ok(())
        }))
    }

    fn set_build_status_provider(&self, provider: Rc<dyn Any>) {
        for m in &self.0.members {
            m.set_build_status_provider(provider.clone());
        }
    }
}
