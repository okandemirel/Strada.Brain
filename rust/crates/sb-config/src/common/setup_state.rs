//! `common/setup-state.ts`: the setup status, its transitions and the post-setup welcome.

use sb_js::number::to_number;
use sb_js::trim;
use sb_log::runtime_paths::Env;
use sb_values::common::setup_contract::{
    POST_SETUP_BOOTSTRAP_LANGUAGES, PostSetupBootstrap, PostSetupBootstrapAutonomy,
    SETUP_QUERY_PARAM, SetupProviderFailure, SetupStatusResponse,
};

/// `SETUP_STATE_DEFAULT_DETAILS[state]`.
pub fn setup_state_default_detail(state: &str) -> Option<&'static str> {
    Some(match state {
        "collecting" => "Waiting for setup to begin.",
        "saved" => "Configuration accepted. Starting Strada on this same URL.",
        "booting" => "Strada is starting the main web app.",
        "ready" => "Strada is ready. Redirecting now.",
        "failed" => "Strada could not finish starting. Re-open setup and fix the configuration.",
        _ => return None,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub enum SetupStatusTransition {
    Reset,
    ConfigSaved {
        detail: Option<String>,
        ready_url: Option<String>,
        provider_warnings: Option<Vec<SetupProviderFailure>>,
        post_setup_bootstrap: Option<PostSetupBootstrap>,
    },
    BootstrapStarting {
        detail: Option<String>,
        ready_url: Option<String>,
    },
    BootstrapReady {
        ready_url: Option<String>,
        detail: Option<String>,
    },
    BootstrapFailed {
        detail: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupBootstrapViewStatus {
    Saved,
    Booting,
    Success,
    Error,
}

impl SetupBootstrapViewStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Saved => "saved",
            Self::Booting => "booting",
            Self::Success => "success",
            Self::Error => "error",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SetupBootstrapView {
    pub save_status: SetupBootstrapViewStatus,
    pub detail: String,
    pub ready_url: Option<String>,
    pub should_poll: bool,
    pub can_retry: bool,
}

fn status(state: &str) -> SetupStatusResponse {
    SetupStatusResponse {
        state: state.to_owned(),
        detail: None,
        ready_url: None,
        provider_failures: None,
        provider_warnings: None,
        post_setup_bootstrap: None,
    }
}

/// `createSetupStatus(state)`; the original's default state is `collecting`.
pub fn create_setup_status(state: &str) -> SetupStatusResponse {
    let mut out = status(state);
    if state != "collecting" {
        out.detail = setup_state_default_detail(state).map(str::to_owned);
        out.ready_url = (state == "ready").then(|| "/".to_owned());
    }
    out
}

/// The status' own detail unless it is blank.
pub fn get_setup_status_detail(state: &str, detail: Option<&str>) -> String {
    match detail.map(trim).filter(|d| !d.is_empty()) {
        Some(detail) => detail.to_owned(),
        None => setup_state_default_detail(state)
            .unwrap_or_default()
            .to_owned(),
    }
}

pub fn transition_setup_status(
    current: &SetupStatusResponse,
    transition: SetupStatusTransition,
) -> SetupStatusResponse {
    let next = |state: &str, detail: Option<String>, ready_url: Option<String>| {
        let mut out = status(state);
        out.detail = detail.or_else(|| setup_state_default_detail(state).map(str::to_owned));
        out.ready_url = ready_url;
        out.provider_warnings = current.provider_warnings.clone();
        out.post_setup_bootstrap = current.post_setup_bootstrap.clone();
        out
    };
    match transition {
        SetupStatusTransition::Reset => create_setup_status("collecting"),
        SetupStatusTransition::ConfigSaved {
            detail,
            ready_url,
            provider_warnings,
            post_setup_bootstrap,
        } => {
            let mut out = next(
                "saved",
                detail,
                ready_url.or_else(|| current.ready_url.clone()),
            );
            out.provider_warnings = provider_warnings.or(out.provider_warnings);
            out.post_setup_bootstrap = post_setup_bootstrap.or(out.post_setup_bootstrap);
            out
        }
        SetupStatusTransition::BootstrapStarting { detail, ready_url } => next(
            "booting",
            detail,
            ready_url.or_else(|| current.ready_url.clone()),
        ),
        SetupStatusTransition::BootstrapReady { ready_url, detail } => next(
            "ready",
            detail,
            Some(ready_url.unwrap_or_else(|| "/".to_owned())),
        ),
        SetupStatusTransition::BootstrapFailed { detail } => {
            next("failed", Some(detail), current.ready_url.clone())
        }
    }
}

/// `None` while the setup is still collecting.
pub fn derive_setup_bootstrap_view(status: &SetupStatusResponse) -> Option<SetupBootstrapView> {
    use SetupBootstrapViewStatus::{Booting, Error, Saved, Success};
    let (save_status, should_poll, can_retry) = match status.state.as_str() {
        "saved" => (Saved, true, false),
        "booting" => (Booting, true, false),
        "ready" => (Success, false, false),
        "failed" => (Error, false, true),
        _ => return None,
    };
    let mut ready_url = status.ready_url.clone();
    if save_status == Success && ready_url.as_deref().is_none_or(str::is_empty) {
        ready_url = Some("/".to_owned());
    }
    Some(SetupBootstrapView {
        save_status,
        detail: get_setup_status_detail(&status.state, status.detail.as_deref()),
        ready_url,
        should_poll,
        can_retry,
    })
}

pub fn build_setup_retry_href() -> String {
    format!("/?{SETUP_QUERY_PARAM}=1&retry=1")
}

/// The welcome in `language`, in English for a language there is none in.
pub fn build_post_setup_welcome_message(language: &str) -> &'static str {
    match language {
        "tr" => include_str!("setup_state_welcome/tr.md"),
        "ja" => include_str!("setup_state_welcome/ja.md"),
        "ko" => include_str!("setup_state_welcome/ko.md"),
        "zh" => include_str!("setup_state_welcome/zh.md"),
        "de" => include_str!("setup_state_welcome/de.md"),
        "es" => include_str!("setup_state_welcome/es.md"),
        "fr" => include_str!("setup_state_welcome/fr.md"),
        _ => include_str!("setup_state_welcome/en.md"),
    }
}

/// The wizard's answers as what the first chat does with them.
pub fn build_post_setup_bootstrap(config: &Env) -> PostSetupBootstrap {
    let language = config
        .get("LANGUAGE_PREFERENCE")
        .map(|raw| trim(raw))
        .filter(|raw| POST_SETUP_BOOTSTRAP_LANGUAGES.contains(raw))
        .unwrap_or("en");
    let autonomy = (config
        .get("AUTONOMOUS_DEFAULT_ENABLED")
        .is_some_and(|v| v == "true"))
    .then(|| {
        let hours = config
            .get("AUTONOMOUS_DEFAULT_HOURS")
            .map_or(f64::NAN, |v| to_number(v));
        PostSetupBootstrapAutonomy {
            enabled: true,
            hours: (hours.is_finite() && (1.0..=168.0).contains(&hours)).then(|| hours.trunc()),
        }
    });
    PostSetupBootstrap {
        language: language.to_owned(),
        autonomy,
    }
}
