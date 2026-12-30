//! `tasks/autonomous-command.ts`: `/autonomous` on, off and status, and the trust the chat
//! confirmation has earned (ADR-017).

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::IChannelSender;
use sb_js::number::{number_to_string, round, to_number};
use sb_memory::memory::unified::StoreError as ProfileError;
use sb_memory::memory::unified::user_profile_store::{
    AutonomousDefaultOptions, AutonomousModeStore, resolve_autonomous_mode_with_default,
};
use sb_rt::start;
use sb_security::security::dm_policy::{AutonomousPreferences, DMPolicy};
use sb_turn::agents::orchestrator_write_gate::ChatWork;
use sb_verify::agents::write_judge::{TRUST_LARGE_AFTER, TRUST_SMALL_AFTER, TrustKind};

use super::heartbeat_loop_ref::HeartbeatLoopRef;
use crate::Error;
use crate::js::awaited;

pub struct AutonomousCommandDeps {
    pub channel: Rc<dyn IChannelSender>,
    pub dm_policy: Option<Rc<DMPolicy>>,
    pub user_profile_store: Option<Rc<dyn AutonomousModeStore>>,
    pub identity_key: String,
    pub default_enabled: bool,
    pub default_hours: f64,
    pub heartbeat_loop: Option<Rc<dyn HeartbeatLoopRef>>,
    /// The source's `chatWorkStore()`.
    pub chat_work: ChatWork,
}

fn trust_label(kind: TrustKind) -> &'static str {
    match kind {
        TrustKind::UnkeptDelete => "deleting files nothing keeps a copy of",
        TrustKind::UnkeptOverwrite => "overwriting files nothing keeps a copy of",
        TrustKind::LargeChange => "large changes",
    }
}

fn records(error: sb_records::store_error::StoreError) -> AppError {
    Error::from(error).into_app()
}

fn profile(error: ProfileError) -> AppError {
    AppError {
        name: error.name().to_owned(),
        ..AppError::new(error.to_string())
    }
}

/// `person` is the sender's platform id, as the confirmation records it.
fn trust_reply(
    chat_work: &ChatWork,
    subcommand: Option<&str>,
    person: &str,
) -> Result<String, AppError> {
    if subcommand == Some("reset") {
        chat_work()?.reset_trust(person).map_err(records)?;
        return Ok("Trust reset: you will be asked again.".to_owned());
    }
    if subcommand.is_some() {
        return Ok("Usage: /autonomous trust [reset]".to_owned());
    }
    let rows = chat_work()?.trust_of(person).map_err(records)?;
    let mut lines = vec!["Earned from your yes answers:".to_owned()];
    for row in rows {
        let large = row.streak >= TRUST_LARGE_AFTER as f64;
        let Some(kind) = TrustKind::parse(&row.kind) else {
            return Err(AppError {
                name: "TypeError".to_owned(),
                ..AppError::new(format!(
                    "Cannot read properties of undefined (reading '{}')",
                    if large { "large" } else { "small" }
                ))
            });
        };
        let size = if large {
            kind.sizes().large
        } else {
            kind.sizes().small
        };
        let covers = if row.streak < TRUST_SMALL_AFTER as f64 {
            format!("asked until {TRUST_SMALL_AFTER} yes answers in a row")
        } else if kind == TrustKind::LargeChange {
            format!(
                "approved up to {} changed and {} deleted files a task",
                size.files, size.deleted
            )
        } else {
            format!("approved up to {} files a task", size.files)
        };
        lines.push(format!(
            "- {} in {}: {} yes in a row, {covers}",
            trust_label(kind),
            row.project,
            number_to_string(row.streak)
        ));
    }
    Ok(if lines.len() > 1 {
        lines.join("\n")
    } else {
        "No trust earned yet.".to_owned()
    })
}

async fn say(deps: &AutonomousCommandDeps, chat_id: &str, text: &str) -> Result<(), AppError> {
    awaited(deps.channel.send_text(chat_id, &text.into())).await
}

/// Runs the command; see `channels/web/instance-access.ts` for who may run which of these.
pub async fn run_autonomous_command(
    deps: Rc<AutonomousCommandDeps>,
    chat_id: String,
    args: Vec<String>,
    user_id: Option<String>,
) -> Result<(), AppError> {
    let subcommand = args.first().map(|a| sb_js::to_lower_case(a));
    // Trust is the confirmation's memory, not the profile's.
    if subcommand.as_deref() == Some("trust") {
        let what = args.get(1).map(|a| sb_js::to_lower_case(a));
        let person = user_id.as_deref().unwrap_or(&chat_id);
        let reply = trust_reply(&deps.chat_work, what.as_deref(), person)?;
        return say(&deps, &chat_id, &reply).await;
    }

    let (Some(dm_policy), Some(profiles)) = (&deps.dm_policy, &deps.user_profile_store) else {
        return say(&deps, &chat_id, "Autonomous mode requires profile store.").await;
    };
    let identity_key = deps.identity_key.as_str();
    let preferences = |autonomous_mode, autonomous_expires_at| AutonomousPreferences {
        autonomous_mode,
        autonomous_expires_at,
    };

    // status / no args → show the current state
    let subcommand = subcommand.unwrap_or_default();
    if subcommand.is_empty() || subcommand == "status" {
        let lookup = {
            let profiles = profiles.clone();
            let identity_key = identity_key.to_owned();
            let defaults = AutonomousDefaultOptions {
                enabled: deps.default_enabled,
                hours: deps.default_hours,
                now: None,
            };
            start(async move {
                resolve_autonomous_mode_with_default(&*profiles, &identity_key, Some(defaults))
                    .await
            })
        };
        let result = lookup.await.map_err(profile)?;
        if !result.enabled {
            dm_policy.init_from_profile(&chat_id, preferences(false, None), Some(identity_key));
            return say(&deps, &chat_id, "Autonomous mode is currently disabled.").await;
        }

        dm_policy.init_from_profile(
            &chat_id,
            preferences(true, result.expires_at),
            Some(identity_key),
        );

        let text = if let Some(remaining) = result.remaining_ms.filter(|ms| *ms > 0.0) {
            let hours = round(remaining / 3_600_000.0 * 10.0) / 10.0;
            format!(
                "Autonomous mode is enabled. {}h remaining.",
                number_to_string(hours)
            )
        } else if result.expires_at.is_some() {
            "Autonomous mode is enabled (expired, pending refresh).".to_owned()
        } else {
            "Autonomous mode is enabled.".to_owned()
        };
        return say(&deps, &chat_id, &text).await;
    }

    // on [hours]
    if subcommand == "on" {
        const MIN_HOURS: f64 = 1.0;
        const MAX_HOURS: f64 = 168.0;

        let mut hours = deps.default_hours;
        if let Some(argument) = args.get(1).filter(|a| !a.is_empty()) {
            let parsed = to_number(argument);
            if parsed.is_nan() || parsed < MIN_HOURS || parsed > MAX_HOURS {
                let text = format!("Invalid hours. Must be between {MIN_HOURS} and {MAX_HOURS}.");
                return say(&deps, &chat_id, &text).await;
            }
            hours = parsed;
        }

        let expires_at = sb_rt::date_now() + hours * 3_600_000.0;
        start(profiles.set_autonomous_mode(identity_key, true, Some(expires_at)))
            .await
            .map_err(profile)?;
        dm_policy.init_from_profile(
            &chat_id,
            preferences(true, Some(expires_at)),
            Some(identity_key),
        );
        // To the daemon's security policy, with the expiry for auto-revocation.
        if let Some(policy) = deps
            .heartbeat_loop
            .as_ref()
            .and_then(|l| l.get_security_policy())
        {
            policy.set_autonomous_override(true, Some(expires_at));
        }

        let text = format!(
            "Autonomous mode enabled for {} hours. I'll execute tasks without asking for approval.",
            number_to_string(hours)
        );
        return say(&deps, &chat_id, &text).await;
    }

    // off
    if subcommand == "off" {
        start(profiles.set_autonomous_mode(identity_key, false, None))
            .await
            .map_err(profile)?;
        dm_policy.init_from_profile(&chat_id, preferences(false, None), Some(identity_key));
        if let Some(policy) = deps
            .heartbeat_loop
            .as_ref()
            .and_then(|l| l.get_security_policy())
        {
            policy.set_autonomous_override(false, None);
        }

        return say(
            &deps,
            &chat_id,
            "Autonomous mode disabled. I'll ask for approval before sensitive operations.",
        )
        .await;
    }

    say(
        &deps,
        &chat_id,
        "Usage: /autonomous on [hours] | off | status | trust [reset]",
    )
    .await
}
