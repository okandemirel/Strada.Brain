//! The cases of `src/core/launcher.test.ts`.

use sb_app::core::launcher::{
    LauncherAction, LauncherMenuContext, RootLaunchOptions, build_launcher_menu,
    get_configured_default_channel, get_launch_default_channel, resolve_quick_launch_action,
};
use sb_log::runtime_paths::Env;

fn channel_of(value: Option<&str>) -> String {
    let env: Env = value
        .map(|v| ("DEFAULT_CHANNEL".to_owned(), v.to_owned()))
        .into_iter()
        .collect();
    get_configured_default_channel(&env)
}

/// `getConfiguredDefaultChannel(env, { refuseRemoved: true })`.
fn launch_channel_of(value: Option<&str>) -> Result<String, String> {
    let env: Env = value
        .map(|v| ("DEFAULT_CHANNEL".to_owned(), v.to_owned()))
        .into_iter()
        .collect();
    get_launch_default_channel(&env).map_err(|error| error.to_string())
}

fn start(channel: &str, daemon_mode: bool) -> Option<LauncherAction> {
    Some(LauncherAction::Start {
        channel_type: channel.to_owned(),
        daemon_mode,
    })
}

fn none() -> RootLaunchOptions {
    RootLaunchOptions::default()
}

fn context(default_channel: &str, dashboard_port: f64) -> LauncherMenuContext {
    LauncherMenuContext {
        default_channel: default_channel.to_owned(),
        web_port: 3000.0,
        dashboard_port,
    }
}

#[test]
fn uses_default_channel_when_it_is_valid() {
    assert_eq!(channel_of(Some("cli")), "cli");
    assert_eq!(channel_of(Some("slack")), "slack");
}

#[test]
fn falls_back_to_web_when_default_channel_is_missing_or_invalid() {
    assert_eq!(channel_of(None), "web");
    assert_eq!(channel_of(Some("desktop")), "web");
}

#[test]
fn refuses_a_launch_whose_default_channel_names_the_removed_one() {
    for value in ["teams", "Teams", "web,teams"] {
        assert_eq!(
            launch_channel_of(Some(value)),
            Err(format!(
                "Invalid channel type in DEFAULT_CHANNEL: {}. Supported: web, telegram, discord, cli, slack",
                value.to_ascii_lowercase()
            )),
            "{value}"
        );
        // Status, kill and restart inference only read the value: they never refuse.
        assert_eq!(channel_of(Some(value)), "web", "{value}");
    }
}

#[test]
fn keeps_the_web_fallback_for_any_other_unknown_value() {
    assert_eq!(launch_channel_of(Some("desktop")), Ok("web".to_owned()));
    assert_eq!(launch_channel_of(None), Ok("web".to_owned()));
}

#[test]
fn resolves_a_single_quick_launch_flag_into_a_start_action() {
    let action = resolve_quick_launch_action;
    assert_eq!(
        action(RootLaunchOptions {
            web: true,
            ..none()
        }),
        start("web", false)
    );
    assert_eq!(
        action(RootLaunchOptions {
            terminal: true,
            ..none()
        }),
        start("cli", false)
    );
    assert_eq!(
        action(RootLaunchOptions {
            cli: true,
            daemon: Some(true),
            ..none()
        }),
        start("cli", true)
    );
}

#[test]
fn combines_several_quick_launch_flags_into_one_multi_channel_start_2026_09_09() {
    assert_eq!(
        resolve_quick_launch_action(RootLaunchOptions {
            web: true,
            telegram: true,
            daemon: Some(true),
            ..none()
        }),
        start("web,telegram", true)
    );
    // --terminal and --cli are the same channel; it is not started twice.
    assert_eq!(
        resolve_quick_launch_action(RootLaunchOptions {
            terminal: true,
            cli: true,
            ..none()
        }),
        start("cli", false)
    );
}

#[test]
fn accepts_a_multi_channel_default_channel_and_labels_it_in_the_menu() {
    assert_eq!(channel_of(Some("web, telegram")), "web,telegram");
    assert_eq!(channel_of(Some("web,whatsapp")), "web");
    let menu = build_launcher_menu(&context("web,telegram", 3001.0));
    assert!(menu[0].label.contains("Web dashboard + Telegram bot"));
    let detail = menu[0].detail.as_deref().unwrap_or_default();
    assert!(detail.contains("http://127.0.0.1:3000"));
    let labels: Vec<&str> = menu.iter().map(|e| e.label.as_str()).collect();
    assert!(!labels.contains(&"Open local web dashboard"));
    assert!(labels.contains(&"Start interactive CLI chat"));
}

#[test]
fn builds_a_launcher_menu_that_includes_default_setup_and_doctor_actions() {
    let entries = build_launcher_menu(&context("web", 3100.0));
    assert_eq!(entries[0].key, "1");
    assert_eq!(Some(entries[0].action.clone()), start("web", false));
    assert!(entries.iter().any(|e| e.action == LauncherAction::Doctor));
    assert!(entries.iter().any(|e| e.action == LauncherAction::Setup));
}
