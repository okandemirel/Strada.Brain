//! `cancel_task`: `/cancel` from the chat surface.

use std::rc::Rc;

use sb_js::json::Value;
use sb_rt::start;

use super::super::{Client, WebChannel};
use super::{incoming, safe_id, text_field, trimmed};

impl WebChannel {
    pub(super) async fn on_cancel_task(
        self,
        chat_id: String,
        client: Option<Rc<Client>>,
        data: Value,
    ) {
        if self.0.handler.borrow().is_none() {
            return;
        }
        let task_id = safe_id(&trimmed(text_field(&data, "taskId")));
        // A named task is checked like the monitor commands; a bare `/cancel` acts only on this
        // chat's own.
        if !task_id.is_empty()
            && !start(self.clone().check_monitor_task_ownership(
                task_id.clone(),
                chat_id.clone(),
                "cancel_task".to_owned(),
            ))
            .await
        {
            return;
        }
        let text = if task_id.is_empty() {
            "/cancel".to_owned()
        } else {
            format!("/cancel {task_id}")
        };
        let msg = incoming(&chat_id, client.as_deref(), text.into());
        self.dispatch(msg, |_| "Failed to cancel task.".into());
    }
}
