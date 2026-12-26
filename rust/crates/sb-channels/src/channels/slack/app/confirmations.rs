//! `requestConfirmation` and the click that answers it.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::ConfirmationRequest;
use sb_contracts::channels::confirmation_payload::confirmation_option_at;
use sb_js::JsString;
use sb_js::json::Value;
use sb_js::jsre::{RegExp, replace};
use sb_log::{Level, Meta};
use sb_rt::{Task, TimerHandle, date_now, set_timeout, start};

use super::chat_id::parse_slack_chat_id;
use super::lifecycle::{SlackChannel, log};
use super::outbound::optional;
use crate::channels::slack::blocks::{create_confirmation_blocks, object};
use crate::channels::slack::bolt::{ActionArgs, BoltApp, Listener, SlackError, member};
use crate::channels::slack::commands::meta_of;
use crate::channels::slack::formatters::escape_slack_text;
use crate::channels::slack::returned;

pub(super) const CONFIRMATION_TIMEOUT_MS: f64 = 5.0 * 60.0 * 1000.0;

/// `PendingConfirmation`.
pub(super) struct Pending {
    pub answer: Task<Result<JsString, AppError>>,
    pub timestamp: f64,
    pub chat_id: String,
    pub user_id: Option<String>,
    /// The caller's option labels; the answer is one of them.
    pub options: Vec<JsString>,
    pub timeout: Option<TimerHandle>,
}

impl SlackChannel {
    /// `requestConfirmation`.
    pub(super) async fn ask(&self, req: ConfirmationRequest) -> Result<JsString, AppError> {
        self.client()?;

        let uuid = (self.0.deps.random_uuid)().replace('-', "");
        let prefix = format!("confirm_{}", sb_js::slice16(&uuid, 0, Some(12)));
        let options = if req.options.is_empty() {
            vec![JsString::from("Approve"), JsString::from("Deny")]
        } else {
            req.options.clone()
        };
        let blocks =
            create_confirmation_blocks(&req.question, req.details.as_ref(), &prefix, &options);

        let target = parse_slack_chat_id(&req.chat_id);
        let mut text = JsString::from("Confirmation required: ");
        text.push(&req.question);
        let args = object([
            ("channel", target.channel_id.clone().into()),
            ("thread_ts", optional(target.thread_ts.as_deref())),
            ("blocks", Value::Array(blocks)),
            ("text", text.into()),
        ]);
        let this = self.clone();
        let result = start(self.clone().with_rate_limit_retry(move || {
            let (this, args) = (this.clone(), args.clone());
            start(async move {
                this.0
                    .rate_limiter
                    .acquire("chat.postMessage", 1)
                    .await
                    .map_err(|e| SlackError::new(e.to_string()))?;
                returned(this.client_now()?.call("chat.postMessage", args)).await
            })
        }))
        .await?;

        if !is_truthy(member(&result, "ts")) {
            return Err(AppError::new("Failed to send confirmation message"));
        }

        let answer: Task<Result<JsString, AppError>> = Task::pending();
        // The timer is cleared by the click or the disconnect.
        let timeout = {
            let (this, key, answer) = (self.clone(), prefix.clone(), answer.clone());
            set_timeout(CONFIRMATION_TIMEOUT_MS, move || {
                let removed = this.0.state.borrow_mut().pending.remove(&key);
                if removed.is_some() {
                    answer.settle(Ok(JsString::from("timeout")));
                }
            })
        };
        let pending = Pending {
            answer: answer.clone(),
            timestamp: date_now(),
            // The click names the bare channel id.
            chat_id: target.channel_id,
            user_id: req.user_id,
            options,
            timeout: Some(timeout),
        };
        self.0.state.borrow_mut().pending.insert(prefix, pending);
        returned(answer).await
    }

    pub(super) fn register_confirmation_handler(&self, app: &dyn BoltApp) {
        let this = self.clone();
        let listener: Listener<ActionArgs> = Rc::new(move |args| {
            let this = this.clone();
            Box::pin(async move {
                (args.ack)(Value::Undefined).await?;
                if let Err(error) = this.answer_click(&args).await {
                    let meta: Meta = [("error", Value::from(error.message))]
                        .into_iter()
                        .collect();
                    log(
                        Level::Error,
                        "Error handling Slack confirmation action",
                        meta,
                    );
                }
                Ok(())
            })
        });
        app.action("confirm_.*", listener);
    }

    async fn answer_click(&self, args: &ActionArgs) -> Result<(), SlackError> {
        let action_id = member(&args.action, "action_id")
            .as_str()
            .cloned()
            .ok_or_else(|| reading(member(&args.action, "action_id"), "replace"))?;

        // `${prefix}_opt<index>`: the labels may hold underscores, the suffix may not.
        #[allow(clippy::unwrap_used)]
        let mut suffix = RegExp::from_str(r"_opt\d+$", "").unwrap();
        let prefix = JsString::from_units(replace(action_id.units(), &mut suffix, &[]));
        let prefix = prefix.to_string_lossy();
        let found = self
            .0
            .state
            .borrow()
            .pending
            .get(&prefix)
            .map(|p| (p.chat_id.clone(), p.user_id.clone(), p.options.clone()));
        let Some((chat_id, requester, options)) = found else {
            return Ok(());
        };

        let body = &args.body;
        let id_of =
            |value: &Value, key: &str| member(value, key).as_str().map(JsString::to_string_lossy);
        let channel = member(body, "channel");
        let user = member(body, "user");
        let channel_id = id_of(channel, "id");
        let actor = id_of(user, "id");
        // The clicker's own workspace in a shared channel.
        let team = match member(user, "team_id") {
            Value::Undefined | Value::Null => id_of(member(body, "team"), "id"),
            _ => id_of(user, "team_id"),
        };
        let both = || {
            let channel = channel_id.as_deref().filter(|c| !c.is_empty())?;
            let actor = actor.as_deref().filter(|a| !a.is_empty())?;
            Some((channel, actor))
        };
        let tell = |text: &'static str| {
            let told = both().map(|(channel, actor)| {
                object([
                    ("channel", channel.into()),
                    ("user", actor.into()),
                    ("text", text.into()),
                ])
            });
            async move {
                if let (Some(args), Some(app)) = (told, self.app()) {
                    app.client().call("chat.postEphemeral", args).await?;
                }
                Ok::<_, SlackError>(())
            }
        };

        if let Some(refusal) = self.refuse_actor(team.as_deref(), actor.as_deref()) {
            log(
                Level::Warn,
                "Unauthorized Slack confirmation click",
                meta_of([
                    ("userId", optional(actor.as_deref())),
                    ("channelId", optional(channel_id.as_deref())),
                ]),
            );
            return tell(refusal).await;
        }

        let elsewhere = channel_id
            .as_deref()
            .is_some_and(|c| !c.is_empty() && c != chat_id);
        let not_the_requester = requester
            .as_deref()
            .is_some_and(|r| !r.is_empty() && actor.as_deref() != Some(r));
        if elsewhere || not_the_requester {
            return tell("Only the original requester can respond to this confirmation.").await;
        }

        // The option the button's index names; a button that names none answers nothing.
        #[allow(clippy::unwrap_used)]
        let mut index = RegExp::from_str(r"_opt(\d+)$", "").unwrap();
        let selected = index.exec(action_id.units()).and_then(|m| {
            let digits = m.group(action_id.units(), 1).unwrap_or_default();
            let number = sb_js::number::to_number(&String::from_utf16_lossy(digits));
            confirmation_option_at(&options, number).cloned()
        });
        let Some(selected) = selected else {
            let meta: Meta = [("actionId", Value::from(action_id))].into_iter().collect();
            log(
                Level::Warn,
                "Slack confirmation click named no option; ignored",
                meta,
            );
            return Ok(());
        };

        let pending = self.0.state.borrow_mut().pending.remove(&prefix);
        if let Some(pending) = pending {
            if let Some(timeout) = &pending.timeout {
                timeout.clear();
            }
            pending.answer.settle(Ok(selected.clone()));
        }

        let (Some(app), Some(channel), Some(message)) =
            (self.app(), body.get("channel"), body.get("message"))
        else {
            return Ok(());
        };
        let readable = |value: &Value, key: &str| match value {
            Value::Null | Value::Undefined => Err(reading(value, key)),
            _ => Ok(member(value, key).clone()),
        };
        let channel = readable(channel, "id")?;
        let ts = readable(message, "ts")?;
        let mut text = JsString::from("Selected: ");
        text.push(&selected);
        let mut shown = JsString::from("✅ *Selected:* ");
        shown.push(&escape_slack_text(&selected));
        let section = object([
            ("type", "section".into()),
            (
                "text",
                object([("type", "mrkdwn".into()), ("text", shown.into())]),
            ),
        ]);
        app.client()
            .call(
                "chat.update",
                object([
                    ("channel", channel),
                    ("ts", ts),
                    ("text", text.into()),
                    ("blocks", Value::Array(vec![section])),
                ]),
            )
            .await?;
        Ok(())
    }
}

/// What reading `key` of `value` throws.
fn reading(value: &Value, key: &str) -> SlackError {
    SlackError::new(match value {
        Value::Undefined => format!("Cannot read properties of undefined (reading '{key}')"),
        Value::Null => format!("Cannot read properties of null (reading '{key}')"),
        _ => format!("actionId.{key} is not a function"),
    })
}

/// JavaScript's truthiness.
pub(super) fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}
