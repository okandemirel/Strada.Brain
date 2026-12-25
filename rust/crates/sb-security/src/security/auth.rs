//! `src/security/auth.ts`: who may use the bot. Paths are the path guard's.

use std::collections::HashSet;

use sb_log::{Meta, MetaValue, get_logger};

use super::access_policy::{
    EmptyAllowlistMode, is_allowed_by_any_of_policy, is_allowed_by_single_id_policy,
};
use crate::Error;

#[derive(Clone, Debug, Default)]
pub struct AuthOptions {
    pub allowed_discord_ids: HashSet<String>,
    pub allowed_discord_roles: HashSet<String>,
}

#[derive(Clone, Debug)]
pub struct AuthManager {
    allowed_telegram_ids: HashSet<i64>,
    allowed_discord_user_ids: HashSet<String>,
    allowed_discord_role_ids: HashSet<String>,
}

fn warn_unauthorized(channel: &str, id: MetaValue) -> Result<(), Error> {
    let meta: Meta = [("userId", id), ("channel", MetaValue::from(channel))]
        .into_iter()
        .collect();
    let message = format!("Unauthorized {channel} access attempt");
    // A transport that fails to take the line fails nothing here.
    let _ = get_logger()?.warn(message, Some(meta));
    Ok(())
}

impl AuthManager {
    pub fn new(allowed_telegram_ids: &[i64], options: AuthOptions) -> Self {
        Self {
            allowed_telegram_ids: allowed_telegram_ids.iter().copied().collect(),
            allowed_discord_user_ids: options.allowed_discord_ids,
            allowed_discord_role_ids: options.allowed_discord_roles,
        }
    }

    pub fn is_telegram_user_allowed(&self, user_id: i64) -> Result<bool, Error> {
        let allowed = is_allowed_by_single_id_policy(
            &user_id,
            &self.allowed_telegram_ids,
            EmptyAllowlistMode::Closed,
        );
        if !allowed {
            warn_unauthorized("telegram", MetaValue::from(user_id as f64))?;
        }
        Ok(allowed)
    }

    pub fn is_discord_user_allowed(
        &self,
        user_id: &str,
        user_roles: &[String],
    ) -> Result<bool, Error> {
        let allowed = is_allowed_by_any_of_policy(
            &user_id.to_owned(),
            &self.allowed_discord_user_ids,
            user_roles,
            &self.allowed_discord_role_ids,
            EmptyAllowlistMode::Closed,
        );
        if !allowed {
            warn_unauthorized("discord", MetaValue::from(user_id))?;
        }
        Ok(allowed)
    }

    pub fn is_discord_id_allowed(&self, user_id: &str) -> bool {
        self.allowed_discord_user_ids.contains(user_id)
    }
}
