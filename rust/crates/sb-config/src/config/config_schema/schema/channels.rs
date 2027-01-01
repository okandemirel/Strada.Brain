//! The fields of Telegram, Discord and Slack.

use sb_js::zod::{self, Schema};

use super::super::parse::{bool_from_string, comma_list, comma_number_list};

pub(super) fn fields() -> Vec<(&'static str, Schema)> {
    vec![
        ("telegramBotToken", zod::string().optional()),
        ("allowedTelegramUserIds", comma_number_list()),
        ("telegramOwnerUserIds", comma_number_list()),
        ("discordBotToken", zod::string().optional()),
        ("discordGuildId", zod::string().optional()),
        ("allowedDiscordUserIds", comma_list()),
        ("allowedDiscordRoleIds", comma_list()),
        ("discordOwnerUserIds", comma_list()),
        ("slackBotToken", zod::string().optional()),
        ("slackSigningSecret", zod::string().optional()),
        ("slackAppToken", zod::string().optional()),
        ("slackSocketMode", bool_from_string(true)),
        ("allowedSlackWorkspaces", comma_list()),
        ("allowedSlackUserIds", comma_list()),
        ("slackOwnerUserIds", comma_list()),
    ]
}
