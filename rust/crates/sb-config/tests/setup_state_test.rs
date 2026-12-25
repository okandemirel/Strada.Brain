//! `common/setup-state.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use sb_config::common::setup_state::*;
use sb_js::json;
use sb_log::runtime_paths::Env;
use sb_values::common::setup_contract::{SetupProviderFailure, is_setup_status_response};

#[test]
fn preserves_provider_warnings_across_bootstrap_transitions() {
    let config = Env::from([
        ("LANGUAGE_PREFERENCE".to_owned(), "tr".to_owned()),
        ("AUTONOMOUS_DEFAULT_ENABLED".to_owned(), "true".to_owned()),
        ("AUTONOMOUS_DEFAULT_HOURS".to_owned(), "24".to_owned()),
    ]);
    let saved = transition_setup_status(
        &create_setup_status("collecting"),
        SetupStatusTransition::ConfigSaved {
            detail: None,
            ready_url: Some("http://127.0.0.1:3000/".to_owned()),
            post_setup_bootstrap: Some(build_post_setup_bootstrap(&config)),
            provider_warnings: Some(vec![SetupProviderFailure {
                provider_id: "kimi".to_owned(),
                provider_name: "Kimi (Moonshot)".to_owned(),
                detail: "Health check failed.".to_owned(),
            }]),
        },
    );

    let booting = transition_setup_status(
        &saved,
        SetupStatusTransition::BootstrapStarting {
            detail: None,
            ready_url: None,
        },
    );
    assert_eq!(booting.provider_warnings, saved.provider_warnings);
    assert_eq!(booting.ready_url.as_deref(), Some("http://127.0.0.1:3000/"));

    let ready = transition_setup_status(
        &booting,
        SetupStatusTransition::BootstrapReady {
            ready_url: Some("/app".to_owned()),
            detail: None,
        },
    );
    assert_eq!(ready.provider_warnings, saved.provider_warnings);
    assert_eq!(ready.post_setup_bootstrap, saved.post_setup_bootstrap);
}

#[test]
fn derives_bootstrap_views_for_ready_and_failed_states() {
    let ready = derive_setup_bootstrap_view(&transition_setup_status(
        &create_setup_status("collecting"),
        SetupStatusTransition::BootstrapReady {
            ready_url: Some("/chat".to_owned()),
            detail: None,
        },
    ));
    assert_eq!(
        ready,
        Some(SetupBootstrapView {
            save_status: SetupBootstrapViewStatus::Success,
            detail: "Strada is ready. Redirecting now.".to_owned(),
            ready_url: Some("/chat".to_owned()),
            should_poll: false,
            can_retry: false,
        })
    );

    let failed = derive_setup_bootstrap_view(&transition_setup_status(
        &create_setup_status("collecting"),
        SetupStatusTransition::BootstrapFailed {
            detail: "Provider preflight failed.".to_owned(),
        },
    ));
    assert_eq!(
        failed,
        Some(SetupBootstrapView {
            save_status: SetupBootstrapViewStatus::Error,
            detail: "Provider preflight failed.".to_owned(),
            ready_url: None,
            should_poll: false,
            can_retry: true,
        })
    );
}

#[test]
fn falls_back_to_canonical_detail_text_when_a_state_omits_detail() {
    assert_eq!(
        get_setup_status_detail("booting", None),
        "Strada is starting the main web app."
    );
}

#[test]
fn preserves_ready_urls_for_booting_and_failed_states() {
    let booting = transition_setup_status(
        &create_setup_status("collecting"),
        SetupStatusTransition::BootstrapStarting {
            detail: None,
            ready_url: Some("http://127.0.0.1:3002/".to_owned()),
        },
    );
    let url = |status| derive_setup_bootstrap_view(status).and_then(|v| v.ready_url);
    assert_eq!(url(&booting).as_deref(), Some("http://127.0.0.1:3002/"));

    let failed = transition_setup_status(
        &booting,
        SetupStatusTransition::BootstrapFailed {
            detail: "Startup timed out.".to_owned(),
        },
    );
    assert_eq!(url(&failed).as_deref(), Some("http://127.0.0.1:3002/"));
}

#[test]
fn builds_a_shared_retry_href() {
    assert_eq!(build_setup_retry_href(), "/?strada-setup=1&retry=1");
}

#[test]
fn rejects_malformed_provider_warning_entries_from_setup_status_payloads() {
    let is = |text| is_setup_status_response(&json::parse(text).unwrap());
    assert!(!is(
        r#"{"state":"saved","providerWarnings":[{"providerId":"kimi","providerName":"Kimi (Moonshot)"}]}"#
    ));
    assert!(is(
        r#"{"state":"saved","providerWarnings":[{"providerId":"kimi","providerName":"Kimi (Moonshot)","detail":"Health check failed."}]}"#
    ));
    assert!(!is(
        r#"{"state":"saved","postSetupBootstrap":{"language":"en","autonomy":{"enabled":true,"hours":200}}}"#
    ));
    assert!(is(
        r#"{"state":"saved","postSetupBootstrap":{"language":"tr"}}"#
    ));
}

#[test]
fn formats_a_localized_post_setup_welcome_message() {
    assert!(build_post_setup_welcome_message("tr").contains("Strada'ya Hoş Geldin"));
    assert!(build_post_setup_welcome_message("en").contains("brief"));
}
