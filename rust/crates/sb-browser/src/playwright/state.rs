//! What the client keeps of the driver's browsers, contexts, pages and frames, and what their
//! events do.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};
use std::rc::{Rc, Weak};

use sb_js::json::Value;
use sb_rt::{Task, Thrown, detach};

use super::connection::{Connection, Node, TARGET_CLOSED};
use super::objects::{DownloadHandle, PageHandle, RequestHandle, ResponseHandle};
use super::protocol::text_at;
use super::routes::{RouteHandle, WebSocketHandle};
use crate::agents::tools::browser_automation::{
    Download, FrameListener, PageListener, PolicyPage, PolicyResponse, ResponseListener,
    RouteHandler, WebSocketHandler,
};

/// What a waiter can be woken by.
#[derive(Clone)]
pub(super) enum Event {
    PageClosed,
    PageCrashed,
    LoadState(String),
    Download(Rc<dyn Download>),
    TimedOut,
}

/// `once` of an event emitter.
#[derive(Default)]
pub(super) struct Emitter {
    next: Cell<u64>,
    waiting: RefCell<BTreeMap<u64, Task<Event>>>,
}

/// One subscription, which ends with it.
pub(super) struct Listener<'a> {
    emitter: &'a Emitter,
    key: u64,
    pub(super) event: Task<Event>,
}

impl Emitter {
    pub(super) fn once(&self) -> Listener<'_> {
        let key = self.next.replace(self.next.get() + 1);
        let event = Task::pending();
        self.waiting.borrow_mut().insert(key, event.clone());
        Listener {
            emitter: self,
            key,
            event,
        }
    }

    fn emit(&self, event: &Event) {
        for task in self.waiting.take().into_values() {
            task.settle(event.clone());
        }
    }
}

impl Drop for Listener<'_> {
    fn drop(&mut self) {
        self.emitter.waiting.borrow_mut().remove(&self.key);
    }
}

pub(super) struct BrowserState {
    /// `_closedPromise`.
    pub(super) closed: Task<()>,
}

pub(super) struct ContextState {
    /// `_closingStatus` is not "none".
    pub(super) closing: Cell<bool>,
    /// `_closedPromise`.
    pub(super) closed: Task<()>,
    pub(super) route: RefCell<Option<RouteHandler>>,
    pub(super) web_socket: RefCell<Option<WebSocketHandler>>,
    pub(super) responses: RefCell<Vec<ResponseListener>>,
    pub(super) pages: RefCell<Vec<PageListener>>,
}

pub(super) struct PageState {
    pub(super) main_frame: Rc<FrameState>,
    pub(super) closed: Cell<bool>,
    crashed: Cell<bool>,
    pub(super) close_was_called: Cell<bool>,
    /// `close` and `crash`.
    pub(super) ended: Emitter,
    pub(super) downloads: Emitter,
    pub(super) navigated: RefCell<Vec<FrameListener>>,
    /// The `page` event has come.
    announced: Cell<bool>,
    /// What its frames navigated to before that.
    early: RefCell<Vec<String>>,
}

impl PageState {
    /// `_closedOrCrashedScope.isClosed()`.
    pub(super) fn has_ended(&self) -> bool {
        self.closed.get() || self.crashed.get()
    }

    fn close(&self) {
        self.closed.set(true);
        self.ended.emit(&Event::PageClosed);
    }

    /// `framenavigated`. The driver of the original announces a popup before its first
    /// navigation, this one after it: until then the navigations are kept for the listeners the
    /// announcement brings.
    fn frame_navigated(&self, url: String) {
        if !self.announced.get() {
            self.early.borrow_mut().push(url);
            return;
        }
        let listeners = self.navigated.borrow().clone();
        for listener in listeners {
            listener(url.clone());
        }
    }

    fn adopt(self: &Rc<Self>, frame: &FrameState) {
        frame.page.replace(Rc::downgrade(self));
        for url in frame.early.take() {
            self.frame_navigated(url);
        }
    }

    fn announce(&self) {
        self.announced.set(true);
        for url in self.early.take() {
            self.frame_navigated(url);
        }
    }
}

pub(super) struct FrameState {
    pub(super) node: Weak<Node>,
    pub(super) url: RefCell<String>,
    pub(super) load_states: RefCell<HashSet<String>>,
    pub(super) loaded: Emitter,
    pub(super) page: RefCell<Weak<PageState>>,
    /// Navigations of a frame whose page is not known yet.
    early: RefCell<Vec<String>>,
}

pub(super) enum State {
    Browser(BrowserState),
    Context(ContextState),
    Page(Rc<PageState>),
    Frame(Rc<FrameState>),
    /// Nothing is kept of it but its initializer.
    Other,
}

impl State {
    pub(super) fn create(
        connection: &Connection,
        kind: &str,
        node: &Weak<Node>,
        initializer: &Value,
    ) -> Self {
        match kind {
            "Browser" => State::Browser(BrowserState {
                closed: Task::pending(),
            }),
            "BrowserContext" => State::Context(ContextState {
                closing: Cell::new(false),
                closed: Task::pending(),
                route: RefCell::default(),
                web_socket: RefCell::default(),
                responses: RefCell::default(),
                pages: RefCell::default(),
            }),
            "Frame" => {
                let states = initializer.get("loadStates").and_then(Value::as_array);
                State::Frame(Rc::new(FrameState {
                    node: node.clone(),
                    url: RefCell::new(text_at(initializer, "url").unwrap_or_default()),
                    load_states: RefCell::new(
                        states
                            .unwrap_or_default()
                            .iter()
                            .filter_map(|s| Some(s.as_str()?.to_string_lossy()))
                            .collect(),
                    ),
                    loaded: Emitter::default(),
                    page: RefCell::default(),
                    early: RefCell::default(),
                }))
            }
            "Page" => {
                let main = connection.channel(initializer, "mainFrame");
                let Some(State::Frame(main_frame)) = main.as_deref().map(|n| &n.state) else {
                    return State::Other;
                };
                let page = Rc::new(PageState {
                    main_frame: main_frame.clone(),
                    closed: Cell::new(
                        initializer.get("isClosed").and_then(Value::as_bool) == Some(true),
                    ),
                    crashed: Cell::new(false),
                    close_was_called: Cell::new(false),
                    ended: Emitter::default(),
                    downloads: Emitter::default(),
                    navigated: RefCell::default(),
                    announced: Cell::new(false),
                    early: RefCell::default(),
                });
                page.adopt(main_frame);
                State::Page(page)
            }
            _ => State::Other,
        }
    }

    pub(super) fn on_event(&self, connection: &Rc<Connection>, event: &str, params: &Value) {
        match self {
            State::Browser(browser) if event == "close" => browser.closed.settle(()),
            State::Context(context) => context.on_event(connection, event, params),
            State::Page(page) => on_page_event(page, connection, event, params),
            State::Frame(frame) => frame.on_event(event, params),
            State::Browser(_) | State::Other => {}
        }
    }

    /// The driver has gone.
    pub(super) fn close(&self) {
        match self {
            State::Browser(browser) => browser.closed.settle(()),
            State::Context(context) => context.close(),
            State::Page(page) => page.close(),
            State::Frame(_) | State::Other => {}
        }
    }
}

impl FrameState {
    fn on_event(&self, event: &str, params: &Value) {
        match event {
            "loadstate" => {
                if let Some(state) = text_at(params, "add") {
                    self.load_states.borrow_mut().insert(state.clone());
                    self.loaded.emit(&Event::LoadState(state));
                }
                if let Some(state) = text_at(params, "remove") {
                    self.load_states.borrow_mut().remove(&state);
                }
            }
            "navigated" => {
                let url = text_at(params, "url").unwrap_or_default();
                self.url.replace(url.clone());
                let failed = text_at(params, "error").is_some_and(|e| !e.is_empty());
                if failed {
                    return;
                }
                let page = self.page.borrow().upgrade();
                match page {
                    Some(page) => page.frame_navigated(url),
                    None => self.early.borrow_mut().push(url),
                }
            }
            _ => {}
        }
    }
}

fn on_page_event(page: &Rc<PageState>, connection: &Rc<Connection>, event: &str, params: &Value) {
    match event {
        "close" => page.close(),
        "crash" => {
            page.crashed.set(true);
            page.ended.emit(&Event::PageCrashed);
        }
        "download" => {
            if let Some(artifact) = connection.channel(params, "artifact") {
                page.downloads
                    .emit(&Event::Download(Rc::new(DownloadHandle {
                        connection: connection.clone(),
                        artifact,
                        suggested_filename: text_at(params, "suggestedFilename")
                            .unwrap_or_default(),
                    })));
            }
        }
        "frameAttached" => {
            if let Some(State::Frame(frame)) = connection
                .channel(params, "frame")
                .as_deref()
                .map(|n| &n.state)
            {
                page.adopt(frame);
            }
        }
        _ => {}
    }
}

impl ContextState {
    fn close(&self) {
        self.closing.set(true);
        self.closed.settle(());
    }

    fn on_event(&self, connection: &Rc<Connection>, event: &str, params: &Value) {
        match event {
            "close" => self.close(),
            "page" => {
                let Some(node) = connection.channel(params, "page") else {
                    return;
                };
                if let Some(page) = PageHandle::of(connection, &node) {
                    let page: Rc<dyn PolicyPage> = Rc::new(page);
                    let listeners = self.pages.borrow().clone();
                    for listener in listeners {
                        listener(page.clone());
                    }
                }
                if let State::Page(page) = &node.state {
                    page.announce();
                }
            }
            "response" => {
                let Some(node) = connection.channel(params, "response") else {
                    return;
                };
                let Some(request) = connection.channel(&node.initializer, "request") else {
                    return;
                };
                let response: Rc<dyn PolicyResponse> = Rc::new(ResponseHandle {
                    url: text_at(&node.initializer, "url").unwrap_or_default(),
                    request: RequestHandle::new(connection, request),
                });
                let listeners = self.responses.borrow().clone();
                for listener in listeners {
                    listener(response.clone());
                }
            }
            "route" => self.on_route(connection, params),
            "webSocketRoute" => {
                let handler = self.web_socket.borrow().clone();
                let node = connection.channel(params, "webSocketRoute");
                if let (Some(handler), Some(node)) = (handler, node) {
                    let socket = Rc::new(WebSocketHandle::new(connection, node));
                    let handled = handler(socket.clone());
                    detach("webSocketRoute", async move {
                        handled.await.map_err(|e| Thrown(e.message))?;
                        let _ = socket.ensure_opened().await;
                        Ok(())
                    });
                }
            }
            _ => {}
        }
    }

    /// The handler answers the route; one that throws leaves it unanswered.
    fn on_route(&self, connection: &Rc<Connection>, params: &Value) {
        let Some(route) = RouteHandle::of(connection, params) else {
            return;
        };
        if self.closing.get() || route.page_close_was_called() {
            return;
        }
        let Some(handler) = self.route.borrow().clone() else {
            return;
        };
        let handled = handler(Rc::new(route));
        detach("route", async move {
            handled.await.map_err(|error| {
                let message = error.message;
                Thrown(if message.contains(TARGET_CLOSED) {
                    format!(
                        "\"{message}\" while running route callback.\n\
                         Consider awaiting `await page.unrouteAll({{ behavior: 'ignoreErrors' }})`\n\
                         before the end of the test to ignore remaining routes in flight."
                    )
                } else {
                    message
                })
            })
        });
    }
}
