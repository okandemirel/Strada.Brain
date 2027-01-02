//! What arrives from a socket: the parse, the rate limit, the session gate and then one module
//! per frame family.

mod access;
mod answers;
mod canvas;
mod chat;
mod control;
mod monitor;
mod task;
mod verify;

use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
use sb_js::json::{self, Value};
use sb_js::{DepthGuard, ErrorKind, JsError, JsString, js_join, template_string, trim_units};
use sb_rt::{date_now, start};

use super::super::ws_protocol::WS_CLOSE_POLICY_VIOLATION;
use super::delivery::text_frame;
use super::session::WS_RATE_WINDOW_MS;
use super::{Client, ConnectionEvents, WebChannel, log_warn};

const MAX_CONTROL_MESSAGE_BYTES: usize = 64 * 1024;
/// Messages per window.
const WS_RATE_LIMIT: f64 = 20.0;

/// Frames that act on the instance or on one task: the socket must have said who it is.
const SESSION_REQUIRED_WS_TYPES: [&str; 14] = [
    // instance:control
    "provider_switch",
    "autonomous_toggle",
    "monitor:pause",
    "monitor:resume",
    // task:control
    "cancel_task",
    "monitor:move_task",
    "monitor:retry_task",
    "monitor:resume_task",
    "monitor:cancel_task",
    "monitor:skip_task",
    "monitor:approve_gate",
    "monitor:reject_gate",
    "verify:check_criterion",
    "verify:gate_decision",
];

/// A thrown `Error`'s message.
type Handled = Result<(), String>;

/// `String(value)`.
fn to_text(value: &Value) -> Result<JsString, String> {
    units_of(value, &mut DepthGuard::new(1000)).map_err(|error| error.message)
}

/// `template_string` keeping the units: an array joins its strings as they are.
fn units_of(value: &Value, depth: &mut DepthGuard) -> Result<JsString, JsError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Array(items) => depth.enter(|depth| {
            let parts = items.iter().map(|item| match item {
                Value::Undefined | Value::Null => Ok(JsString::new()),
                other => units_of(other, depth),
            });
            Ok(js_join(&parts.collect::<Result<Vec<_>, _>>()?, ","))
        })?,
        other => template_string(other, depth).map(JsString::from),
    }
}

/// `String(data[key] ?? "")`.
fn string_or_empty(data: &Value, key: &str) -> Result<JsString, String> {
    match data.get(key) {
        None | Some(Value::Null | Value::Undefined) => Ok(JsString::new()),
        Some(value) => to_text(value),
    }
}

/// `typeof data[key] === "string" ? data[key] : ""`.
fn text_field<'a>(data: &'a Value, key: &str) -> &'a [u16] {
    data.get(key)
        .and_then(Value::as_str)
        .map_or(&[], JsString::units)
}

fn trimmed(units: &[u16]) -> JsString {
    JsString::from_units(trim_units(units).to_vec())
}

/// `/^[a-zA-Z0-9_-]+$/.test(text) ? text : ""`.
fn safe_id(text: &JsString) -> String {
    let safe = !text.is_empty()
        && text.units().iter().all(|&unit| {
            u8::try_from(unit).is_ok_and(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        });
    if safe {
        text.to_string_lossy()
    } else {
        String::new()
    }
}

/// `Boolean(value)`.
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null | Value::Undefined) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => *n != 0.0 && !n.is_nan(),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// The message a frame of this connection stands for.
fn incoming(chat_id: &str, client: Option<&Client>, text: JsString) -> IncomingMessage {
    let profile_id = client.map_or_else(
        || chat_id.to_owned(),
        |client| client.profile_id.borrow().clone(),
    );
    IncomingMessage {
        channel_type: ChannelType::Web,
        chat_id: chat_id.to_owned(),
        conversation_id: Some(profile_id.clone()),
        monitor_scope: None,
        user_id: profile_id,
        text,
        attachments: None,
        reply_to: None,
        reply_token: None,
        timestamp: date_now(),
    }
}

impl WebChannel {
    fn send_text_frame(&self, chat_id: &str, text: &str) {
        self.send_to_client(chat_id, text_frame("text", text.into()));
    }

    /// `this.handler(msg).catch(…)`: not awaited.
    fn dispatch(
        &self,
        msg: IncomingMessage,
        failure: impl FnOnce(&sb_contracts::AppError) -> JsString + 'static,
    ) {
        let handler = self.0.handler.borrow().clone();
        let Some(handler) = handler else { return };
        let chat_id = msg.chat_id.clone();
        let channel = self.clone();
        start(handler(msg)).react(move |result| {
            if let Err(error) = result {
                channel.send_to_client(&chat_id, text_frame("text", failure(error)));
            }
        });
    }

    /// The `'message'` listener of a socket.
    pub(super) fn on_ws_message(self, connection: &ConnectionEvents, raw: &[u8]) {
        let warn = |chat_id: &str, error: String| {
            log_warn(
                "WebSocket message handler error",
                &[("chatId", chat_id.into()), ("error", error.into())],
            );
        };
        let data = match json::parse(&String::from_utf8_lossy(raw)) {
            Ok(data) => data,
            // Malformed JSON is ignored.
            Err(error) if error.kind == ErrorKind::SyntaxError => return,
            Err(error) => return warn(&connection.chat_id.borrow(), error.message),
        };
        if matches!(data, Value::Null) {
            return warn(
                &connection.chat_id.borrow(),
                "Cannot read properties of null (reading 'type')".to_owned(),
            );
        }
        let kind = data.get("type").and_then(Value::as_str);
        let initializes =
            kind.is_some_and(|kind| *kind == *"session_init" || *kind == *"reconnect");
        if !connection.assigned_id.get() && initializes {
            match self.initialize_session(&connection.client, &data) {
                Ok(chat_id) => {
                    *connection.chat_id.borrow_mut() = chat_id;
                    connection.assigned_id.set(true);
                }
                Err(error) => warn(&connection.chat_id.borrow(), error.message().to_owned()),
            }
            return;
        }
        connection.assigned_id.set(true);
        let chat_id = connection.chat_id.borrow().clone();
        let logged = chat_id.clone();
        start(self.handle_ws_message(chat_id, data)).react(move |handled| {
            if let Err(error) = handled {
                warn(&logged, error.clone());
            }
        });
    }

    /// Counts the frame; `false` when the socket is over its limit and was closed.
    fn within_rate_limit(&self, chat_id: &str, client: &Client) -> bool {
        let now = date_now();
        if now - client.window_start.get() > WS_RATE_WINDOW_MS {
            client.msg_count.set(0.0);
            client.window_start.set(now);
        }
        client.msg_count.set(client.msg_count.get() + 1.0);
        if client.msg_count.get() <= WS_RATE_LIMIT {
            return true;
        }
        self.send_text_frame(chat_id, "Rate limit exceeded. Please slow down.");
        // The `close` listener does the teardown.
        client
            .ws
            .close(Some(WS_CLOSE_POLICY_VIOLATION), b"Rate limit exceeded");
        false
    }

    async fn handle_ws_message(self, chat_id: String, data: Value) -> Handled {
        let client = self.0.clients.borrow().get(&chat_id).cloned();
        if let Some(client) = &client
            && !self.within_rate_limit(&chat_id, client)
        {
            return Ok(());
        }

        let kind_text = to_text(data.get("type").unwrap_or(&Value::Undefined))?;
        if let Some(required) = SESSION_REQUIRED_WS_TYPES
            .iter()
            .find(|required| kind_text == **required)
            && !self.has_initialized_session(&chat_id, *required)
        {
            return Ok(());
        }

        let Some(Value::String(kind)) = data.get("type") else {
            return Ok(());
        };
        let kind = kind.to_string_lossy();
        match kind.as_str() {
            "message" => start(self.on_chat_message(chat_id, client, data)).await?,
            "confirmation_response" => self.on_confirmation_response(&chat_id, &data)?,
            "feedback" => self.on_feedback(&chat_id, client.as_deref(), &data)?,
            // Held for the owner's decision (W10-16).
            "provider_switch" => self.on_provider_switch(&chat_id, client.as_deref(), &data)?,
            "autonomous_toggle" => self.on_autonomous_toggle(&chat_id, client.as_deref(), &data),
            // End of the W10-16 block.
            "cancel_task" => start(self.on_cancel_task(chat_id, client, data)).await,
            "monitor:move_task" => start(self.on_move_task(chat_id, data)).await?,
            "monitor:retry_task" | "monitor:resume_task" | "monitor:cancel_task" => {
                start(self.on_task_event(chat_id, kind, data)).await?;
            }
            "monitor:pause" | "monitor:resume" => self.on_run_control(&chat_id, &kind, &data),
            "monitor:skip_task" | "monitor:approve_gate" | "monitor:reject_gate" => {
                start(self.on_gate_control(chat_id, kind, data)).await;
            }
            "verify:check_criterion" => start(self.on_check_criterion(chat_id, data)).await?,
            "verify:gate_decision" => start(self.on_gate_decision(chat_id, data)).await,
            // Held for the owner's decision (W10-29).
            "canvas:user_shapes" => self.on_canvas_user_shapes(&data),
            _ => {}
        }
        Ok(())
    }
}
