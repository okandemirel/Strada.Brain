//! `/autonomous` and `/token`.

use sb_js::JsString;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::number::to_locale_string_en_us;
use sb_memory::memory::unified::user_profile_store::AutonomousModeStore;

use super::super::access::identity_key;
use super::super::budget_parse::{
    TOKEN_BUDGET_MAX, TOKEN_BUDGET_MIN, parse_token_budget_input, validate_token_budget,
};
use super::dispatch::CommandHandler;
use crate::js::awaited;
use crate::tasks::autonomous_command::{AutonomousCommandDeps, run_autonomous_command};

impl CommandHandler {
    pub(super) async fn handle_autonomous(
        &self,
        chat_id: &str,
        args: &[String],
        user_id: Option<&str>,
    ) -> Result<(), AppError> {
        let deps = AutonomousCommandDeps {
            channel: self.channel.clone(),
            dm_policy: self.dm_policy.clone(),
            user_profile_store: self
                .user_profile_store
                .clone()
                .map(|store| store as Rc<dyn AutonomousModeStore>),
            identity_key: identity_key(chat_id, user_id),
            default_enabled: self.autonomous_default_enabled,
            default_hours: self.autonomous_default_hours,
            heartbeat_loop: self.wired(|w| w.heartbeat_loop.clone()),
            chat_work: self.chat_work.clone(),
        };
        awaited(run_autonomous_command(
            Rc::new(deps),
            chat_id.to_owned(),
            args.to_vec(),
            user_id.map(str::to_owned),
        ))
        .await
    }

    /// `/token <value>`: the interactive token budget at run time.
    pub(super) async fn handle_token(
        &self,
        chat_id: &str,
        words: &[JsString],
    ) -> Result<(), AppError> {
        let Some(budget) = self.wired(|w| w.budget.clone()) else {
            return self
                .say(
                    chat_id,
                    "Token budget manager is not available in this runtime.",
                )
                .await;
        };

        let first = words.first().map(JsString::units).unwrap_or_default();
        let typed = JsString::from_units(sb_js::trim_units(first).to_vec());
        let raw = typed.to_string_lossy();
        let raw = raw.as_str();
        if raw.is_empty() {
            return self
                .say(
                    chat_id,
                    "Usage: /token <value> (e.g. /token 500k, /token 1_000_000)",
                )
                .await;
        }

        let Some(parsed) = parse_token_budget_input(raw) else {
            let after = "\" as a token count. Examples: -1, unlimited, 500, 500k, 500_000.";
            return self
                .say_about(chat_id, "Could not parse \"", &typed, after)
                .await;
        };

        // The accepted range is shared with the recovery sentence.
        let Some(validated) = validate_token_budget(parsed) else {
            let text = format!(
                "Token budget must be -1 (unlimited) or between {} and {}.",
                to_locale_string_en_us(TOKEN_BUDGET_MIN),
                to_locale_string_en_us(TOKEN_BUDGET_MAX)
            );
            return self.say(chat_id, &text).await;
        };

        if let Err(error) = budget.set_interactive_token_budget(validated) {
            let text = format!(
                "⚠️ Budget update failed: {}. Use `/token <value>` to retry.",
                error.message
            );
            return self.markdown(chat_id, &text).await;
        }

        let label = if validated == -1.0 {
            "sınırsız (unlimited)".to_owned()
        } else {
            format!("{} token", to_locale_string_en_us(validated))
        };

        let text = [
            "*Token bütçesi güncellendi*",
            "",
            &format!("Interactive bütçe: `{label}`"),
            "",
            "Devam etmek için `/retry` veya `/continue` kullan.",
        ]
        .join("\n");
        self.markdown(chat_id, &text).await
    }
}
