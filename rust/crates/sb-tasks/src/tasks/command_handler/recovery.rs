//! Resuming a checkpoint: `/retry`, `/continue` and the recovery sentences.
//!
//! The steps are those of a state machine: find the checkpoint, else fall back to the blocked
//! task; refuse while an attempt runs; dispatch; report.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::tasks::types::{TaskCommand, TaskStatus};
use sb_goals::tasks::checkpoint_replay::{
    CheckpointStore, ReplayStart, ReplayTasks, describe_resume_failure, format_checkpoint_stage,
    replay_by_hand, replayable_checkpoint, truncate,
};
use sb_js::json::Value;
use sb_js::number::{number_to_string, round, to_locale_string_en_us};
use sb_js::{DepthGuard, JsError, JsString};
use sb_records::checkpoint_store::Checkpoint;
use sb_rt::start;

use super::access::type_error;
use super::budget_parse::{TOKEN_BUDGET_MAX, TOKEN_BUDGET_MIN, validate_token_budget};
use super::commands::CommandHandler;
use super::format::{cat, join, units};
use super::ports::ResumeOrchestrator;
use crate::js::awaited;
use crate::tasks::orchestrator_intent_parser::{
    IntentParseContext, RecoveryKind, parse_recovery_intent,
};

static UNDEFINED: Value = Value::Undefined;
const MIN_CONFIDENCE: f64 = 0.8;
/// Arrays nested deeper than this end `String()` in the original with a `RangeError`.
const TEMPLATE_DEPTH: usize = 3000;

fn js_error(error: JsError) -> AppError {
    AppError {
        name: format!("{:?}", error.kind),
        ..AppError::new(error.message)
    }
}

/// `` `${value}` `` of a value of the checkpoint's payload.
fn template(value: &Value) -> Result<JsString, AppError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        other => sb_js::template_string(other, &mut DepthGuard::new(TEMPLATE_DEPTH))
            .map(|text| text.into())
            .map_err(js_error),
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

fn unreadable(of: &Value, property: &str) -> AppError {
    let of = if matches!(of, Value::Null) {
        "null"
    } else {
        "undefined"
    };
    type_error(format!(
        "Cannot read properties of {of} (reading '{property}')"
    ))
}

/// `value.toLocaleString()`.
fn locale_string(value: &Value) -> Result<JsString, AppError> {
    match value {
        Value::Undefined | Value::Null => Err(unreadable(value, "toLocaleString")),
        Value::Number(n) => Ok(to_locale_string_en_us(*n).into()),
        Value::Array(items) => {
            let parts: Vec<JsString> = items
                .iter()
                .map(|item| match item {
                    Value::Undefined | Value::Null => Ok(JsString::new()),
                    other => locale_string(other),
                })
                .collect::<Result<_, _>>()?;
            Ok(join(&parts, ","))
        }
        other => template(other),
    }
}

fn property<'a>(of: &'a Value, key: &str) -> &'a Value {
    of.as_object()
        .and_then(|object| object.get(key))
        .unwrap_or(&UNDEFINED)
}

fn field<'a>(checkpoint: &'a Checkpoint, key: &str) -> &'a Value {
    checkpoint.as_object().get(key).unwrap_or(&UNDEFINED)
}

/// The lines that describe a checkpoint, under the verb's heading.
fn header_lines(verb: &str, cp: &Checkpoint) -> Result<Vec<JsString>, AppError> {
    let task_id = field(cp, "taskId");
    let stage = field(cp, "stage");
    let stage_label = match stage {
        Value::String(stage) => format_checkpoint_stage(stage),
        other => template(other)?,
    };

    let files = field(cp, "touchedFiles");
    let touched: JsString = match files {
        Value::Undefined | Value::Null => return Err(unreadable(files, "length")),
        Value::Array(files) if !files.is_empty() => {
            let shown: Vec<JsString> = files
                .iter()
                .take(5)
                .map(|file| {
                    let file = template(file)?;
                    Ok(cat(&[&units("`"), file.units(), &units("`")]))
                })
                .collect::<Result<_, AppError>>()?;
            join(&shown, ", ")
        }
        Value::String(files) if !files.is_empty() => {
            return Err(type_error(
                "cp.touchedFiles.slice(...).map is not a function",
            ));
        }
        _ => "(none)".into(),
    };
    let budget = field(cp, "budgetState");
    let budget_line: JsString = if truthy(budget) {
        let used = locale_string(property(budget, "used"))?;
        let limit = locale_string(property(budget, "budget"))?;
        cat(&[
            &units("Budget: `"),
            used.units(),
            &units("` / `"),
            limit.units(),
            &units("` tokens used"),
        ])
    } else {
        JsString::new()
    };
    let intent = field(cp, "inferredIntent");
    let intent_line = if truthy(intent) {
        cat(&[&units("Inferred intent: "), template(intent)?.units()])
    } else {
        JsString::new()
    };

    let heading = format!("*{verb} from checkpoint*");
    let task = cat(&[&units("Task: `"), template(task_id)?.units(), &units("`")]);
    let stage_line = cat(&[&units("Stage: "), stage_label.units()]);

    // `truncate(cp.lastUserMessage, 240)`.
    let message = field(cp, "lastUserMessage");
    let message = match message {
        Value::String(text) => truncate(text, 240.0),
        other if !truthy(other) => JsString::new(),
        Value::Array(items) if items.len() <= 240 => template(message)?,
        Value::Array(items) => {
            let kept = template(&Value::from(items[..237].to_vec()))?;
            cat(&[kept.units(), &units("...")])
        }
        _ => return Err(type_error("s.slice is not a function")),
    };
    let message_line = cat(&[&units("Last user message: "), message.units()]);
    let touched_line = cat(&[&units("Touched files: "), touched.units()]);

    // The empty strings of the list, the one under the heading too, are filtered out.
    Ok([
        heading.into(),
        task,
        stage_line,
        message_line,
        touched_line,
        budget_line,
        intent_line,
    ]
    .into_iter()
    .filter(|line: &JsString| !line.is_empty())
    .collect())
}

fn task_id_of(cp: &Checkpoint) -> String {
    cp.task_id()
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

impl CommandHandler {
    fn replay_tasks(&self) -> Rc<dyn ReplayTasks> {
        self.task_manager.clone()
    }

    /// The newest checkpoint of the chat (and the caller) that still has work to replay.
    async fn find_checkpoint(
        &self,
        store: Rc<dyn CheckpointStore>,
        chat_id: &str,
        user_id: Option<&str>,
    ) -> Result<Option<Checkpoint>, AppError> {
        start(replayable_checkpoint(
            store,
            self.replay_tasks(),
            chat_id.into(),
            user_id.map(JsString::from),
        ))
        .await
    }

    pub(super) async fn handle_retry(
        &self,
        chat_id: &str,
        user_id: Option<&str>,
    ) -> Result<(), AppError> {
        awaited(self.replay_last_checkpoint(chat_id, "Retrying", user_id)).await
    }

    /// An alias of `/retry` that reads as "session-level resume".
    pub(super) async fn handle_continue(
        &self,
        chat_id: &str,
        user_id: Option<&str>,
    ) -> Result<(), AppError> {
        awaited(self.replay_last_checkpoint(chat_id, "Resuming", user_id)).await
    }

    /// Replays by hand through the orchestrator, holding the blocked row meanwhile.
    async fn replay(
        &self,
        orchestrator: Rc<dyn ResumeOrchestrator>,
        chat_id: &str,
        task_id: String,
        user_id: Option<&str>,
    ) -> Result<ReplayStart, AppError> {
        let chat_id = chat_id.to_owned();
        let user_id = user_id.map(str::to_owned);
        let resumed = task_id.clone();
        start(replay_by_hand(self.replay_tasks(), task_id, move || {
            orchestrator.continue_from_checkpoint(chat_id, resumed, user_id)
        }))
        .await
    }

    async fn replay_last_checkpoint(
        &self,
        chat_id: &str,
        verb_label: &str,
        user_id: Option<&str>,
    ) -> Result<(), AppError> {
        let Some(store) = self.wired(|w| w.checkpoint_store.clone()) else {
            return self
                .say(
                    chat_id,
                    "Checkpoint store is not available in this runtime.",
                )
                .await;
        };

        let cp = match self.find_checkpoint(store, chat_id, user_id).await {
            Ok(cp) => cp,
            Err(error) => {
                let text = format!("Failed to read checkpoint: {}", error.message);
                return self.say(chat_id, &text).await;
            }
        };
        let Some(cp) = cp else {
            return self.resubmit_blocked(chat_id, user_id).await;
        };

        let task_id = task_id_of(&cp);
        if awaited(self.refuse_while_running(chat_id, &task_id)).await? {
            return Ok(());
        }

        let mut lines = header_lines(verb_label, &cp)?;
        // With no orchestrator only what the checkpoint holds is shown.
        let mut footer = "_No orchestrator wired in this runtime — resend the original request to retry manually._";
        if let Some(orchestrator) = self.wired(|w| w.orchestrator.clone()) {
            footer = match self.replay(orchestrator, chat_id, task_id, user_id).await {
                Ok(ReplayStart::Resumed { .. }) => "▶️ Resumed. Watching for new activity...",
                Ok(ReplayStart::NotFound { .. }) => describe_resume_failure(Some("not_found")),
                Ok(ReplayStart::Error { reason }) => describe_resume_failure(reason.as_deref()),
                Err(error) => describe_resume_failure(Some(&error.message)),
            };
        }

        lines.push(JsString::new());
        lines.push(footer.into());
        self.markdown_js(chat_id, &join(&lines, "\n")).await
    }

    /// No checkpoint (the task blocked before its goal tree existed): the newest blocked task's
    /// own prompt is submitted again.
    async fn resubmit_blocked(&self, chat_id: &str, user_id: Option<&str>) -> Result<(), AppError> {
        let blocked = self
            .task_manager
            .list_tasks(chat_id, Some(10.0))?
            .into_iter()
            .find(|t| t.status == TaskStatus::Blocked);
        let Some(blocked) = blocked else {
            return self
                .say(
                    chat_id,
                    "No pending checkpoint found. Use /tasks to see recent activity.",
                )
                .await;
        };
        if awaited(self.refuse_while_running(chat_id, &blocked.id)).await? {
            return Ok(());
        }
        let text = format!(
            "No checkpoint stored — resubmitting blocked task `{}` from its original prompt.",
            blocked.id
        );
        self.say(chat_id, &text).await?;
        let (submitted, reason) = match self.wired(|w| w.orchestrator.clone()) {
            Some(orchestrator) => {
                let result = awaited(
                    orchestrator
                        .resubmit_blocked_task(blocked.id.clone(), user_id.map(str::to_owned)),
                )
                .await?;
                (result.submitted, result.reason)
            }
            None => (false, Some("no orchestrator wired".to_owned())),
        };
        if !submitted {
            let text = format!(
                "Resubmit failed: {}",
                reason.as_deref().unwrap_or("unknown reason")
            );
            self.say(chat_id, &text).await?;
        }
        Ok(())
    }

    /// Reads a plain message as a recovery intent (retry, resume, budget) and acts on it. True
    /// when the message was handled.
    pub(super) async fn implicit_recovery(
        &self,
        chat_id: String,
        text: JsString,
        user_id: Option<String>,
        channel_type: Option<String>,
    ) -> Result<bool, AppError> {
        let (Some(store), Some(_)) =
            self.wired(|w| (w.checkpoint_store.clone(), w.orchestrator.clone()))
        else {
            return Ok(false);
        };
        let trimmed = JsString::from_units(sb_js::trim_units(text.units()).to_vec());
        if trimmed.is_empty() {
            return Ok(false);
        }
        let user_id = user_id.as_deref();

        let Ok(Some(cp)) = self.find_checkpoint(store, &chat_id, user_id).await else {
            return Ok(false);
        };

        let intent = parse_recovery_intent(IntentParseContext {
            message: &trimmed,
            has_pending_checkpoint: true,
            last_checkpoint_stage: cp.stage().and_then(|s| s.to_utf8()).as_deref(),
        });
        let confident = intent.confidence >= MIN_CONFIDENCE;
        let task_id = task_id_of(&cp);
        let chat_id = chat_id.as_str();

        if intent.kind == RecoveryKind::UpdateBudget
            && confident
            && let Some(token_k) = intent.token_k.filter(|k| *k > 0.0)
        {
            let Some(budget) = self.wired(|w| w.budget.clone()) else {
                return Ok(false);
            };
            // The instance-wide budget, set by sentence instead of by `/token`: the same owner
            // rule. Refused means not resumed either.
            let caller = Self::caller_of(chat_id, user_id, channel_type.as_deref());
            let figure = [format!("{}k", number_to_string(token_k)).into()];
            if awaited(self.refused_for_caller(&caller, TaskCommand::Token, &figure)).await? {
                return Ok(true);
            }
            let Some(new_budget) = validate_token_budget(token_k * 1000.0) else {
                let text = format!(
                    "Ignoring implicit budget change — value out of range (must be {}..{} tokens). Use `/token <value>` to set explicitly.",
                    to_locale_string_en_us(TOKEN_BUDGET_MIN),
                    to_locale_string_en_us(TOKEN_BUDGET_MAX)
                );
                self.markdown(chat_id, &text).await?;
                return Ok(true);
            };
            if let Err(error) = budget.set_interactive_token_budget(new_budget) {
                // Claimed as handled, so the sentence does not become a task.
                let text = format!(
                    "⚠️ Budget update failed: {}. Use `/token <value>` to retry.",
                    error.message
                );
                self.markdown(chat_id, &text).await?;
                return Ok(true);
            }
            let text = format!(
                "✓ Token budget updated to **{}K**. Resuming last task...",
                number_to_string(round(new_budget / 1000.0))
            );
            self.markdown(chat_id, &text).await?;
            awaited(self.trigger_checkpoint_resume(chat_id, task_id, user_id)).await?;
            return Ok(true);
        }

        let goes_on = match intent.kind {
            RecoveryKind::Retry | RecoveryKind::Resume => true,
            RecoveryKind::UpdateBudget => intent.and_continue == Some(true),
            _ => false,
        };
        if goes_on && confident {
            if awaited(self.refuse_while_running(chat_id, &task_id)).await? {
                return Ok(true);
            }
            self.markdown(chat_id, "▶️ Resuming last task...").await?;
            awaited(self.trigger_checkpoint_resume(chat_id, task_id, user_id)).await?;
            return Ok(true);
        }

        Ok(false)
    }

    /// Resumes through the orchestrator and reports a failure.
    async fn trigger_checkpoint_resume(
        &self,
        chat_id: &str,
        task_id: String,
        user_id: Option<&str>,
    ) -> Result<(), AppError> {
        let Some(orchestrator) = self.wired(|w| w.orchestrator.clone()) else {
            return Ok(());
        };
        if awaited(self.refuse_while_running(chat_id, &task_id)).await? {
            return Ok(());
        }
        let reason = match self.replay(orchestrator, chat_id, task_id, user_id).await? {
            ReplayStart::Resumed { .. } => return Ok(()),
            ReplayStart::NotFound { reason } | ReplayStart::Error { reason } => reason,
        };
        let mapped = describe_resume_failure(reason.as_deref());
        let text = format!("Could not resume automatically. {mapped} Type /retry to try again.");
        self.markdown(chat_id, &text).await
    }
}
