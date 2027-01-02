//! The `monitor:*` commands of the board, forwarded to the workspace bus.

use sb_js::json::{self, Object, Value};
use sb_js::{JsString, len16};
use sb_rt::start;
use sb_security::channels::web::instance_access::InstanceSurface;

use super::super::super::ws_protocol::spread_object;
use super::super::{WebChannel, log_warn, object};
use super::{Handled, MAX_CONTROL_MESSAGE_BYTES, safe_id, string_or_empty, text_field, trimmed};

/// `JSON.stringify(data).length > MAX_CONTROL_MESSAGE_BYTES`.
pub(super) fn too_large(data: &Value) -> bool {
    json::stringify(data).is_ok_and(|text| len16(&text) > MAX_CONTROL_MESSAGE_BYTES)
}

impl WebChannel {
    /// Without a bus the command is answered and dropped.
    fn has_bus(&self, chat_id: &str) -> bool {
        if self.0.workspace_bus_emitter.borrow().is_some() {
            return true;
        }
        self.send_to_client(
            chat_id,
            object([
                ("type", "text".into()),
                (
                    "text",
                    "Monitor bridge is not available. Please try again.".into(),
                ),
            ]),
        );
        false
    }

    /// `this.workspaceBusEmitter(event, payload)`.
    pub(super) fn emit(&self, event: &str, payload: Value) -> Option<bool> {
        let emitter = self.0.workspace_bus_emitter.borrow().clone();
        emitter.and_then(|emitter| emitter(event, payload))
    }

    /// The emitter may have been taken away while ownership was asked.
    fn emit_after_await(&self, event: &str, payload: Value) -> Handled {
        if self.0.workspace_bus_emitter.borrow().is_none() {
            return Err("this.workspaceBusEmitter is not a function".to_owned());
        }
        self.emit(event, payload);
        Ok(())
    }

    fn reject_task_id(event: &str, raw: JsString) {
        log_warn(
            &format!("{event} rejected — invalid taskId"),
            &[("raw", raw.into())],
        );
    }

    pub(super) async fn on_move_task(self, chat_id: String, data: Value) -> Handled {
        const EVENT: &str = "monitor:move_task";
        if !self.has_bus(&chat_id) {
            return Ok(());
        }
        let raw_task = string_or_empty(&data, "taskId")?;
        let task_id = safe_id(&raw_task);
        let root_id = safe_id(&string_or_empty(&data, "rootId")?);
        let node_id = safe_id(&string_or_empty(&data, "nodeId")?);
        let column = |key| {
            data.get(key)
                .and_then(Value::as_str)
                .map(|text| text.slice(0, Some(64)))
                .unwrap_or_default()
        };
        let columns = ["toColumn", "fromColumn", "newStatus", "newReviewStatus"]
            .map(|key| (key, column(key)));
        if task_id.is_empty() {
            Self::reject_task_id(EVENT, raw_task);
            return Ok(());
        }
        if !start(
            self.clone()
                .check_monitor_task_ownership(task_id.clone(), chat_id, EVENT.into()),
        )
        .await
        {
            return Ok(());
        }
        let mut payload = Object::new();
        payload.insert("type", EVENT);
        payload.insert("taskId", task_id);
        for (key, value) in [("rootId", root_id), ("nodeId", node_id)] {
            if !value.is_empty() {
                payload.insert(key, value);
            }
        }
        for (key, value) in columns {
            if !value.is_empty() {
                payload.insert(key, value);
            }
        }
        self.emit_after_await(EVENT, Value::Object(payload))
    }

    /// `monitor:retry_task`, `monitor:resume_task` and `monitor:cancel_task`.
    pub(super) async fn on_task_event(
        self,
        chat_id: String,
        event: String,
        data: Value,
    ) -> Handled {
        if !self.has_bus(&chat_id) {
            return Ok(());
        }
        let raw_task = string_or_empty(&data, "taskId")?;
        let task_id = safe_id(&raw_task);
        if task_id.is_empty() {
            Self::reject_task_id(&event, raw_task);
            return Ok(());
        }
        if !start(self.clone().check_monitor_task_ownership(
            task_id.clone(),
            chat_id,
            event.as_str().into(),
        ))
        .await
        {
            return Ok(());
        }
        let root_id = safe_id(&string_or_empty(&data, "rootId")?);
        let node_id = safe_id(&string_or_empty(&data, "nodeId")?);
        let mut payload = Object::new();
        payload.insert("type", event.as_str());
        payload.insert("taskId", task_id);
        for (key, value) in [("rootId", root_id), ("nodeId", node_id)] {
            if !value.is_empty() {
                payload.insert(key, value);
            }
        }
        self.emit_after_await(&event, Value::Object(payload))
    }

    /// `monitor:pause` and `monitor:resume` name no task: they act on the whole run.
    pub(super) fn on_run_control(&self, chat_id: &str, event: &str, data: &Value) {
        if too_large(data) {
            return;
        }
        if !self.allow_ws_action(
            InstanceSurface::InstanceControl,
            chat_id,
            None,
            Some(&event.into()),
        ) {
            return;
        }
        self.emit(event, data.clone());
    }

    /// `monitor:skip_task`, `monitor:approve_gate` and `monitor:reject_gate`.
    pub(super) async fn on_gate_control(self, chat_id: String, event: String, data: Value) {
        if too_large(&data) {
            return;
        }
        let raw_task = trimmed(text_field(&data, "taskId"));
        let task_id = safe_id(&raw_task);
        if task_id.is_empty() {
            Self::reject_task_id(&event, raw_task);
            return;
        }
        if !start(self.clone().check_monitor_task_ownership(
            task_id.clone(),
            chat_id,
            event.as_str().into(),
        ))
        .await
        {
            return;
        }
        let mut payload = spread_object(&data);
        payload.insert("taskId", task_id);
        self.emit(&event, Value::Object(payload));
    }
}
