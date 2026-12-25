//! `Route` and `WebSocketRoute` of the JS client.

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::{Object, Value};
use sb_rt::{Task, race, start};

use super::connection::{Answer, Connection, Node};
use super::objects::RequestHandle;
use super::protocol::{encoded, name_values, object, text_at};
use super::state::Event;
use crate::agents::tools::browser_automation::{
    Fulfillment, PolicyRequest, PolicyRoute, PolicyWebSocketRoute, Reply, header_entries,
    set_header,
};

pub(super) struct RouteHandle {
    connection: Rc<Connection>,
    node: Rc<Node>,
    request: RequestHandle,
    handled: Rc<Cell<bool>>,
}

impl RouteHandle {
    /// The route a `route` event names.
    pub(super) fn of(connection: &Rc<Connection>, params: &Value) -> Option<Self> {
        let node = connection.channel(params, "route")?;
        let request = connection.channel(&node.initializer, "request")?;
        Some(Self {
            connection: connection.clone(),
            request: RequestHandle::new(connection, request),
            node,
            handled: Rc::default(),
        })
    }

    pub(super) fn page_close_was_called(&self) -> bool {
        self.request
            .page()
            .is_some_and(|page| page.close_was_called.get())
    }

    /// `_handleRoute` of a command raced with the end of the page, which is no error.
    fn command(
        &self,
        api: &'static str,
        method: &'static str,
        params: impl FnOnce() -> Result<Object, AppError>,
    ) -> Reply<()> {
        let sent = if self.handled.get() {
            Err(AppError::new("Route is already handled!"))
        } else {
            params().map(|params| self.connection.call(&self.node, api, method, params))
        };
        let (handled, page) = (self.handled.clone(), self.request.page());
        start(async move {
            let answer = sent?;
            match page {
                Some(page) if page.has_ended() => {}
                Some(page) => {
                    let ended = page.ended.once();
                    race(vec![page_end(ended.event.clone()), outcome(answer)])
                        .await
                        .value?;
                }
                None => {
                    answer.await?;
                }
            }
            handled.set(true);
            Ok(())
        })
    }
}

fn page_end(ended: Task<Event>) -> Reply<()> {
    start(async move {
        ended.await;
        Ok(())
    })
}

fn outcome(answer: Answer) -> Reply<()> {
    start(async move {
        answer.await?;
        Ok(())
    })
}

/// `getMimeTypeForPath(path)` of a spool file, which is always `body.bin`.
const SPOOL_CONTENT_TYPE: &str = "application/octet-stream";

/// The parameters `route.fulfill` sends.
fn fulfill_params(response: &Fulfillment) -> Result<Object, AppError> {
    let body = match &response.path {
        Some(path) => Some(std::fs::read(path).map_err(|e| {
            let call = format!("open '{path}'");
            AppError::new(sb_rt::common::rename::FsError::new(&e, &call).message)
        })?),
        None => response.body.as_deref().map(<[u8]>::to_vec),
    };
    let mut headers = Object::new();
    for (name, value) in &response.headers {
        set_header(&mut headers, &sb_js::to_lower_case(name), value);
    }
    match &response.content_type {
        Some(content_type) if !content_type.is_empty() => {
            headers.insert("content-type", content_type.as_str());
        }
        _ if response.path.is_some() => {
            headers.insert("content-type", SPOOL_CONTENT_TYPE);
        }
        _ => {}
    }
    let length = body.as_ref().map_or(0, Vec::len);
    if length > 0 && !headers.contains_key("content-length") {
        headers.insert("content-length", length.to_string());
    }
    let status = if response.status == 0.0 {
        200.0
    } else {
        response.status
    };
    Ok(object([
        ("status", status.into()),
        ("headers", name_values(header_entries(&headers))),
        ("isBase64", body.is_some().into()),
        ("body", body.map_or(Value::Undefined, |body| encoded(&body))),
    ]))
}

impl PolicyRoute for RouteHandle {
    fn request(&self) -> Rc<dyn PolicyRequest> {
        Rc::new(self.request.clone())
    }

    fn continue_(&self) -> Reply<()> {
        self.command("route.continue", "continue", || {
            Ok(object([("isFallback", false.into())]))
        })
    }

    fn abort(&self, error_code: &str) -> Reply<()> {
        self.command("route.abort", "abort", || {
            Ok(object([("errorCode", error_code.into())]))
        })
    }

    fn fulfill(&self, response: Fulfillment) -> Reply<()> {
        self.command("route.fulfill", "fulfill", || fulfill_params(&response))
    }
}

pub(super) struct WebSocketHandle {
    connection: Rc<Connection>,
    node: Rc<Node>,
}

impl WebSocketHandle {
    pub(super) fn new(connection: &Rc<Connection>, node: Rc<Node>) -> Self {
        Self {
            connection: connection.clone(),
            node,
        }
    }

    /// `_afterHandle()`: the page sees the socket open, and then what the handler did with it.
    pub(super) fn ensure_opened(&self) -> Answer {
        let api = "webSocketRoute.ensureOpened";
        self.connection
            .call(&self.node, api, "ensureOpened", Object::new())
    }
}

impl PolicyWebSocketRoute for WebSocketHandle {
    fn url(&self) -> String {
        text_at(&self.node.initializer, "url").unwrap_or_default()
    }

    /// A failure is swallowed.
    fn close(&self, code: f64, reason: &str) -> Reply<()> {
        let params = object([
            ("code", code.into()),
            ("reason", reason.into()),
            ("wasClean", true.into()),
        ]);
        let api = "webSocketRoute.close";
        let answer = self.connection.call(&self.node, api, "closePage", params);
        start(async move {
            let _ = answer.await;
            Ok(())
        })
    }
}
