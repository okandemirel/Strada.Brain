//! `provider_switch` and `autonomous_toggle`. Held for the owner's decision (W10-16): the whole
//! module goes with them.

use sb_contracts::channels::channel_messages_interface::limit_incoming_text;
use sb_js::JsString;
use sb_js::json::Value;
use sb_js::number::number_to_string;
use sb_security::channels::web::instance_access::InstanceSurface;

use super::super::{Client, WebChannel};
use super::{Handled, incoming, string_or_empty, trimmed, truthy};

/// Keeps the ASCII letters, digits and `allowed`.
fn keep(text: &JsString, allowed: &str) -> String {
    text.units()
        .iter()
        .filter_map(|&unit| u8::try_from(unit).ok().map(char::from))
        .filter(|c| c.is_ascii_alphanumeric() || allowed.contains(*c))
        .collect()
}

impl WebChannel {
    pub(super) fn on_provider_switch(
        &self,
        chat_id: &str,
        client: Option<&Client>,
        data: &Value,
    ) -> Handled {
        let provider = trimmed(string_or_empty(data, "provider")?.units());
        if provider.is_empty() || self.0.handler.borrow().is_none() {
            return Ok(());
        }
        // One daemon, one selection: a guest's switch would change everyone's.
        let mut what = JsString::from("provider switch to ");
        what.push(&provider);
        if !self.allow_ws_action(InstanceSurface::InstanceControl, chat_id, None, Some(&what)) {
            return Ok(());
        }
        let model = data
            .get("model")
            .and_then(Value::as_str)
            .map(|model| trimmed(model.units()))
            .unwrap_or_default();
        let safe_provider = keep(&provider, "._-");
        let safe_model = keep(&model, "._:-/");
        let hard_pin = matches!(data.get("hardPin"), Some(Value::Bool(true)))
            || data
                .get("selectionMode")
                .and_then(Value::as_str)
                .is_some_and(|mode| *mode == *"strada-hard-pin");
        let selection = if safe_model.is_empty() {
            safe_provider
        } else {
            format!("{safe_provider}/{safe_model}")
        };
        let text = if hard_pin {
            format!("/model pin {selection}")
        } else {
            format!("/model {selection}")
        };
        let msg = incoming(chat_id, client, limit_incoming_text(&text.into()));
        self.dispatch(msg, |_| {
            "Failed to switch provider. Please try again.".into()
        });
        Ok(())
    }

    pub(super) fn on_autonomous_toggle(
        &self,
        chat_id: &str,
        client: Option<&Client>,
        data: &Value,
    ) {
        let enabled = truthy(data.get("enabled"));
        if self.0.handler.borrow().is_none() {
            return;
        }
        let state = if enabled { "on" } else { "off" };
        let what = JsString::from(format!("autonomous {state}").as_str());
        if !self.allow_ws_action(InstanceSurface::InstanceControl, chat_id, None, Some(&what)) {
            return;
        }
        let mut text = format!("/autonomous {state}");
        if let Some(Value::Number(hours)) = data.get("hours")
            && *hours > 0.0
        {
            text.push(' ');
            text.push_str(&number_to_string(*hours));
        }
        let msg = incoming(chat_id, client, limit_incoming_text(&text.into()));
        self.dispatch(msg, |_| {
            "Failed to toggle autonomous mode. Please try again.".into()
        });
    }
}
