//! The agent identity and the notice after a crash.

use sb_js::JsString;
use sb_js::date::to_iso_string;
use sb_js::number::number_to_string;
use sb_records::identity::crash_recovery::{CrashRecoveryContext, format_downtime};
use sb_records::identity::identity_state::IdentityState;

use crate::error::PromptError;
use crate::js;

fn iso(t: f64) -> Result<String, PromptError> {
    to_iso_string(t).ok_or(PromptError::InvalidTime)
}

/// The identity section: name, boot number, uptime, creation date.
pub fn build_identity_section(state: &IdentityState) -> Result<JsString, PromptError> {
    let created = iso(state.first_boot_ts)?;
    let boot_date = created.split('T').next().unwrap_or_default();
    let last_active = if state.last_activity_ts > 0.0 {
        iso(state.last_activity_ts)?
    } else {
        "never".to_owned()
    };
    let uptime = format_downtime(state.cumulative_uptime_ms);
    let boots = number_to_string(state.boot_count);

    let mut lines: Vec<JsString> = vec![
        "\n## Agent Identity".into(),
        format!("**Name:** {}", state.agent_name).into(),
        format!("**Boot #:** {boots}").into(),
        format!("**Uptime (total):** {uptime}").into(),
        format!("**Created:** {boot_date}").into(),
        format!("**Last active:** {last_active}").into(),
    ];

    if !state.project_context.is_empty() {
        lines.push(js::concat(&[
            &js::units("**Project:** "),
            state.project_context.units(),
        ]));
    }

    let plural = if state.boot_count != 1.0 { "s" } else { "" };
    lines.push("".into());
    lines.push(
        format!(
            "Your experience level reflects {boots} session{plural} and {uptime} of operation."
        )
        .into(),
    );

    let mut out = js::join(&lines, "\n");
    out.push_str("\n");
    Ok(out)
}

/// The notice after an unclean shutdown.
pub fn build_crash_notification_section(
    context: &CrashRecoveryContext,
) -> Result<String, PromptError> {
    let last_activity = iso(context.last_activity_ts)?;
    let trees = context.interrupted_trees.len();
    let measured = context.interrupted_trees_measured;

    let mut lines: Vec<String> = vec![
        "\n## Crash Recovery Notice".to_owned(),
        "You experienced an unexpected shutdown. Here is the context:".to_owned(),
        format!("- **Downtime:** {}", format_downtime(context.downtime_ms)),
        format!("- **Last activity:** {last_activity}"),
        format!(
            "- **Boot #:** {} (recovered from crash)",
            number_to_string(context.boot_count)
        ),
        if measured {
            format!("- **Interrupted goal trees:** {trees} goal tree(s) were mid-execution")
        } else {
            "- **Interrupted goal trees:** unknown (goal-tree detection did not run)".to_owned()
        },
        String::new(),
    ];

    let rest: &[&str] = if trees > 0 {
        &[
            "The user will be presented with recovery options for interrupted goals.",
            "Acknowledge the crash naturally in your first response. Mention what happened",
            "(unexpected shutdown, downtime duration) and that you've detected interrupted work.",
            "Let the user know they can resume or discard the interrupted tasks.",
        ]
    } else {
        // Only goal trees are counted, so an empty count does not show that nothing was lost.
        &[
            if measured {
                "No interrupted goal trees were found; that count covers goal trees only."
            } else {
                "Whether any goal tree was interrupted is unknown: detection did not run."
            },
            "A background task or delegation that ran without a goal tree is not counted, and the shutdown",
            "may have stopped it. Acknowledge the unexpected shutdown briefly, and do not claim that nothing was lost.",
        ]
    };
    lines.extend(rest.iter().map(|&s| s.to_owned()));

    Ok(lines.join("\n") + "\n")
}
