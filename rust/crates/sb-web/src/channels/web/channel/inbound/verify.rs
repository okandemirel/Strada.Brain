//! `verify:*`: the acceptance checks of a task and the verdict on its gate.

use sb_channels::channels::npm_check_command::npm_check_cwd;
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::get_logger_safe;
use sb_rt::start;

use super::super::{WebChannel, log_warn, meta, object};
use super::monitor::too_large;
use super::{Handled, safe_id, text_field, trimmed};

const MAX_CONCURRENT_VERIFY_PER_PROCESS: usize = 4;

impl WebChannel {
    pub(in super::super) fn send_check_result(
        &self,
        chat_id: &str,
        task_id: JsString,
        criterion_id: JsString,
        rest: Vec<(&'static str, JsString)>,
    ) {
        let mut frame = sb_js::json::Object::new();
        frame.insert("type", "verify:check_result");
        frame.insert("taskId", task_id);
        frame.insert("criterionId", criterion_id);
        for (key, value) in rest {
            frame.insert(key, value);
        }
        self.send_to_client(chat_id, Value::Object(frame));
    }

    pub(super) async fn on_check_criterion(self, chat_id: String, data: Value) -> Handled {
        if too_large(&data) {
            return Ok(());
        }
        let raw_task = trimmed(text_field(&data, "taskId"));
        let task_id = safe_id(&raw_task);
        let raw_criterion = trimmed(text_field(&data, "criterionId"));
        let criterion_id = safe_id(&raw_criterion);
        let check_type = JsString::from_units(text_field(&data, "checkType").to_vec());
        let known = ["build", "test", "manual"]
            .into_iter()
            .find(|known| check_type == *known);
        let Some(check_type) = known.filter(|_| !task_id.is_empty() && !criterion_id.is_empty())
        else {
            log_warn(
                "verify:check_criterion rejected — invalid payload",
                &[
                    ("taskId", raw_task.to_string_lossy().into()),
                    ("criterionId", raw_criterion.to_string_lossy().into()),
                    ("checkType", check_type.to_string_lossy().into()),
                ],
            );
            let or = |safe: String, raw: JsString| {
                if safe.is_empty() { raw } else { safe.into() }
            };
            self.send_check_result(
                &chat_id,
                or(task_id, raw_task),
                or(criterion_id, raw_criterion),
                vec![
                    ("status", "fail".into()),
                    ("error", "Invalid verification request".into()),
                ],
            );
            return Ok(());
        };
        let refuse = |error: String| {
            self.send_check_result(
                &chat_id,
                task_id.as_str().into(),
                criterion_id.as_str().into(),
                vec![("status", "fail".into()), ("error", error.into())],
            );
        };

        if check_type == "manual" {
            self.send_check_result(
                &chat_id,
                task_id.as_str().into(),
                criterion_id.as_str().into(),
                vec![
                    ("status", "pass".into()),
                    ("evidence", "Manual check acknowledged.".into()),
                ],
            );
            return Ok(());
        }

        let ownership = start(self.clone().check_task_ownership(
            task_id.clone(),
            chat_id.clone(),
            "verify".to_owned(),
        ))
        .await;
        if !ownership.allowed {
            let reason = self.task_refusal_reason(
                &task_id,
                &chat_id,
                ownership.owner.as_deref(),
                "verify:check_criterion",
            );
            refuse(format!("Refused: {reason}"));
            return Ok(());
        }

        // One check per chat and four in the process.
        let running = self.0.inflight_verify.borrow().get(&chat_id).copied();
        if let Some(running) = running {
            refuse(format!(
                "Another verification ({running}) is already running for this session. Wait for \
                 it to finish."
            ));
            return Ok(());
        }
        if self.0.inflight_verify.borrow().len() >= MAX_CONCURRENT_VERIFY_PER_PROCESS {
            refuse("Server is busy running other verifications. Try again shortly.".to_owned());
            return Ok(());
        }
        self.0
            .inflight_verify
            .borrow_mut()
            .insert(chat_id.clone(), check_type);
        let cwd = npm_check_cwd().map_err(|error| error.message)?;
        drop(start(self.clone().run_verification(
            chat_id,
            task_id,
            criterion_id,
            check_type,
            cwd,
        )));
        Ok(())
    }

    pub(super) async fn on_gate_decision(self, chat_id: String, data: Value) {
        if too_large(&data) {
            return;
        }
        let raw_task = trimmed(text_field(&data, "taskId"));
        let task_id = safe_id(&raw_task);
        let verdict = JsString::from_units(text_field(&data, "verdict").to_vec());
        let note = data
            .get("note")
            .and_then(Value::as_str)
            .map(|note| note.slice(0, Some(2000)))
            .unwrap_or_default();
        let allowed = ["approve", "request_changes", "escalate"]
            .into_iter()
            .find(|allowed| verdict == *allowed);
        let Some(verdict) = allowed.filter(|_| !task_id.is_empty()) else {
            log_warn(
                "verify:gate_decision rejected — invalid payload",
                &[
                    ("taskId", raw_task.to_string_lossy().into()),
                    ("verdict", verdict.to_string_lossy().into()),
                ],
            );
            let shown = if task_id.is_empty() {
                raw_task
            } else {
                task_id.into()
            };
            self.send_to_client(
                &chat_id,
                object([
                    ("type", "verify:gate_ack".into()),
                    ("taskId", shown.into()),
                    ("accepted", false.into()),
                    ("supervisorVerdict", "invalid_request".into()),
                ]),
            );
            return;
        };

        let ownership = start(self.clone().check_task_ownership(
            task_id.clone(),
            chat_id.clone(),
            "verify".to_owned(),
        ))
        .await;
        if !ownership.allowed {
            let reason = self.task_refusal_reason(
                &task_id,
                &chat_id,
                ownership.owner.as_deref(),
                "verify:gate_decision",
            );
            self.send_to_client(
                &chat_id,
                object([
                    ("type", "verify:gate_ack".into()),
                    ("taskId", task_id.into()),
                    ("accepted", false.into()),
                    ("supervisorVerdict", "invalid_request".into()),
                    ("reason", format!("Refused: {reason}").into()),
                ]),
            );
            return;
        }

        let _ = get_logger_safe().info(
            "verify:gate_decision received",
            meta(&[
                ("taskId", task_id.as_str().into()),
                ("verdict", verdict.into()),
                ("noteLength", (note.len() as f64).into()),
            ]),
        );
        // Forwarded only when the emitter reports a subscriber.
        let forwarded = self.emit(
            "verify:gate_decision",
            object([
                ("type", "verify:gate_decision".into()),
                ("taskId", task_id.as_str().into()),
                ("verdict", verdict.into()),
                ("note", note.into()),
            ]),
        ) == Some(true);
        if !forwarded {
            let installed = self.0.workspace_bus_emitter.borrow().is_some();
            log_warn(
                "verify:gate_decision has no consumer — verdict NOT enforced",
                &[
                    ("taskId", task_id.as_str().into()),
                    ("verdict", verdict.into()),
                    ("emitterInstalled", installed.into()),
                ],
            );
        }
        self.send_to_client(
            &chat_id,
            object([
                ("type", "verify:gate_ack".into()),
                ("taskId", task_id.into()),
                ("accepted", (forwarded && verdict == "approve").into()),
                ("supervisorVerdict", verdict.into()),
                ("enforced", forwarded.into()),
            ]),
        );
    }
}
