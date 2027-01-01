//! Slack, Discord and Telegram.

#[derive(Clone, Debug, PartialEq)]
pub struct SlackConfig {
    pub bot_token: Option<String>,
    pub signing_secret: Option<String>,
    pub app_token: Option<String>,
    pub socket_mode: bool,
    pub allowed_workspaces: Option<Vec<String>>,
    pub allowed_user_ids: Option<Vec<String>>,
    /// The operator on this channel: ids that hold the instance owner's chat powers.
    pub owner_user_ids: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DiscordConfig {
    pub bot_token: Option<String>,
    pub guild_id: Option<String>,
    pub allowed_user_ids: Vec<String>,
    pub allowed_role_ids: Vec<String>,
    /// See [`SlackConfig::owner_user_ids`].
    pub owner_user_ids: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TelegramConfig {
    pub bot_token: Option<String>,
    pub allowed_user_ids: Vec<f64>,
    /// See [`SlackConfig::owner_user_ids`].
    pub owner_user_ids: Option<Vec<f64>>,
}
