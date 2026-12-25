use super::Fields;
use crate::config::config_types::types::channels::{
    DiscordConfig, SlackConfig, TeamsAppType, TeamsConfig, TelegramConfig,
};

/// `...(ids?.length ? { ownerUserIds: ids } : {})`.
fn named<T>(ids: Option<Vec<T>>) -> Option<Vec<T>> {
    ids.filter(|ids| !ids.is_empty())
}

pub(super) fn telegram(f: &Fields) -> TelegramConfig {
    TelegramConfig {
        bot_token: f.opt("telegramBotToken"),
        allowed_user_ids: f.opt_numbers("allowedTelegramUserIds").unwrap_or_default(),
        owner_user_ids: named(f.opt_numbers("telegramOwnerUserIds")),
    }
}

pub(super) fn discord(f: &Fields) -> DiscordConfig {
    DiscordConfig {
        bot_token: f.opt("discordBotToken"),
        guild_id: f.opt("discordGuildId"),
        allowed_user_ids: f.strings("allowedDiscordUserIds"),
        allowed_role_ids: f.strings("allowedDiscordRoleIds"),
        owner_user_ids: named(f.opt_strings("discordOwnerUserIds")),
    }
}

pub(super) fn slack(f: &Fields) -> SlackConfig {
    SlackConfig {
        bot_token: f.opt("slackBotToken"),
        signing_secret: f.opt("slackSigningSecret"),
        app_token: f.opt("slackAppToken"),
        socket_mode: f.flag("slackSocketMode"),
        allowed_workspaces: f.opt_strings("allowedSlackWorkspaces"),
        allowed_user_ids: f.opt_strings("allowedSlackUserIds"),
        owner_user_ids: named(f.opt_strings("slackOwnerUserIds")),
    }
}

pub(super) fn teams(f: &Fields) -> TeamsConfig {
    TeamsConfig {
        app_id: f.opt("teamsAppId"),
        app_password: f.opt("teamsAppPassword"),
        // Tenancy fields show only when configured, so the default is decided downstream.
        app_type: f.opt_pick("teamsAppType", TeamsAppType::parse),
        app_tenant_id: f.opt("teamsAppTenantId").filter(|id| !id.is_empty()),
        allowed_user_ids: f.strings("teamsAllowedUserIds"),
        allow_open_access: f.flag("teamsAllowOpenAccess"),
        owner_user_ids: named(f.opt_strings("teamsOwnerUserIds")),
    }
}
