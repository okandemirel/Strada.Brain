//! Feedback by emoji reactions.

use std::rc::Rc;

use sb_contracts::learning::feedback::response_attribution::{
    ReactionSource, ReactionTarget, ReactionType,
};
use sb_js::json::Value;
use sb_log::Level;

use super::lifecycle::{SlackChannel, error_meta, log};
use crate::channels::slack::bolt::{BoltApp, EventArgs, Listener, SlackError, member};

const MAX_SEEN_REACTIONS: usize = 500;

/// `${value}`.
fn shown(value: &Value) -> String {
    match value {
        Value::String(s) => s.to_string_lossy(),
        Value::Null => "null".to_owned(),
        Value::Number(n) => sb_js::number::number_to_string(*n),
        Value::Bool(b) => b.to_string(),
        Value::Undefined => "undefined".to_owned(),
        _ => "[object Object]".to_owned(),
    }
}

/// A member of `event.item`, which throws where there is no item.
fn item_member<'a>(event: &'a Value, key: &str) -> Result<&'a Value, SlackError> {
    match member(event, "item") {
        item @ (Value::Null | Value::Undefined) => Err(SlackError::new(format!(
            "Cannot read properties of {} (reading '{key}')",
            shown(item)
        ))),
        item => Ok(member(item, key)),
    }
}

/// `${event.user}:${item.ts ?? ""}:${event.reaction}`.
fn dedup_key(event: &Value) -> Result<String, SlackError> {
    let ts = match item_member(event, "ts")? {
        Value::Null | Value::Undefined => String::new(),
        ts => shown(ts),
    };
    Ok(format!(
        "{}:{ts}:{}",
        shown(member(event, "user")),
        shown(member(event, "reaction"))
    ))
}

impl SlackChannel {
    pub(super) fn register_reaction_handlers(&self, app: &dyn BoltApp) {
        let this = self.clone();
        let added: Listener<EventArgs> = Rc::new(move |args| {
            let this = this.clone();
            Box::pin(async move {
                if let Err(error) = this.reaction_added(&args) {
                    log(
                        Level::Debug,
                        "Error handling reaction feedback",
                        error_meta(&error.message, []),
                    );
                }
                Ok(())
            })
        });
        app.event("reaction_added", added);

        // A reaction taken back is fresh feedback when it comes again.
        let this = self.clone();
        let removed: Listener<EventArgs> = Rc::new(move |args| {
            let this = this.clone();
            Box::pin(async move {
                match dedup_key(&args.event) {
                    Ok(key) => {
                        this.0.state.borrow_mut().seen_reactions.remove(&key);
                    }
                    Err(error) => log(
                        Level::Debug,
                        "Error handling reaction removal",
                        error_meta(&error.message, []),
                    ),
                }
                Ok(())
            })
        });
        app.event("reaction_removed", removed);
    }

    fn reaction_added(&self, args: &EventArgs) -> Result<(), SlackError> {
        let (port, bot_user_id) = {
            let state = self.0.state.borrow();
            (state.feedback_port.clone(), state.bot_user_id.clone())
        };
        let Some(port) = port else { return Ok(()) };
        let event = &args.event;
        let user = member(event, "user").as_str().map(|u| u.to_string_lossy());

        // Never the bot's own reactions.
        if bot_user_id.is_some() && user == bot_user_id {
            return Ok(());
        }
        // The event names no team for the reacting user, so the workspace checked is the one it
        // was delivered for. Before the dedup entry, so that a refusal shadows nothing.
        let team = member(&args.body, "team_id")
            .as_str()
            .map(|t| t.to_string_lossy());
        if self
            .refuse_actor(team.as_deref(), user.as_deref())
            .is_some()
        {
            return Ok(());
        }

        let reaction = member(event, "reaction").as_str();
        let feedback = match reaction.and_then(|r| r.to_utf8()).as_deref() {
            Some("+1" | "thumbsup") => ReactionType::ThumbsUp,
            Some("-1" | "thumbsdown") => ReactionType::ThumbsDown,
            _ => return Ok(()),
        };

        let channel = item_member(event, "channel")?.as_str();
        let ts = item_member(event, "ts")?.as_str();
        let (Some(channel), Some(ts)) = (
            channel.filter(|c| !c.is_empty()),
            ts.filter(|t| !t.is_empty()),
        ) else {
            return Ok(());
        };

        // Once per user, message and reaction, until the reaction is removed.
        let key = dedup_key(event)?;
        {
            let mut state = self.0.state.borrow_mut();
            if state.seen_reactions.contains_key(&key) {
                return Ok(());
            }
            state.seen_reactions.insert(key, ());
            if state.seen_reactions.len() > MAX_SEEN_REACTIONS {
                state.seen_reactions.pop_front();
            }
        }

        // Attributed through the reacted-to message, not the channel.
        let target = ReactionTarget {
            chat_id: channel.to_string_lossy(),
            message_ref: Some(ts.to_string_lossy()),
        };
        port.react(feedback, target, user.as_deref(), ReactionSource::Reaction);
        Ok(())
    }
}
