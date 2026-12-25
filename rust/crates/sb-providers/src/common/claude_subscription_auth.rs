//! `common/claude-subscription-auth.ts`.

use sb_contracts::AppError;
use sb_js::json::{self, Value};
use sb_js::{JsString, trim};
use sb_log::runtime_paths::Env;

use super::cli_process::{
    SpawnSync, SyncOptions, SyncStdio, SystemSpawnSync, process_env, process_platform,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaudeSubscriptionAuthIssue {
    MissingAuthToken,
    ClaudeCliUnavailable,
    InvalidAuthStatus,
}

impl ClaudeSubscriptionAuthIssue {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MissingAuthToken => "missing-auth-token",
            Self::ClaudeCliUnavailable => "claude-cli-unavailable",
            Self::InvalidAuthStatus => "invalid-auth-status",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClaudeSubscriptionAuthInspection {
    pub ok: bool,
    pub issue: Option<ClaudeSubscriptionAuthIssue>,
    pub detail: String,
    pub auth_token: Option<String>,
    pub logged_in: Option<bool>,
    pub auth_method: Option<JsString>,
    pub subscription_type: Option<JsString>,
}

#[derive(Default)]
pub struct InspectClaudeSubscriptionAuthOptions<'a> {
    pub auth_token: Option<String>,
    pub env: Option<&'a Env>,
    pub platform: Option<String>,
    /// The machine's when absent.
    pub spawn_sync: Option<&'a dyn SpawnSync>,
}

/// Bound on `claude auth status`: the call is synchronous.
const AUTH_STATUS_TIMEOUT_MS: u32 = 5000;

const NEEDS_TOKEN: &str = "Claude subscription mode requires a Claude auth token. Run `claude auth login --claudeai`, then `claude setup-token`, paste the generated token, or switch Claude to API-key mode.";

fn failed(issue: ClaudeSubscriptionAuthIssue, detail: &str) -> ClaudeSubscriptionAuthInspection {
    ClaudeSubscriptionAuthInspection {
        issue: Some(issue),
        detail: detail.to_owned(),
        ..ClaudeSubscriptionAuthInspection::default()
    }
}

fn read_claude_auth_status(
    spawn_sync: &dyn SpawnSync,
    platform: &str,
) -> Result<ClaudeSubscriptionAuthInspection, AppError> {
    use ClaudeSubscriptionAuthIssue::{ClaudeCliUnavailable, InvalidAuthStatus, MissingAuthToken};
    let command = if platform == "win32" {
        "claude.cmd"
    } else {
        "claude"
    };
    let result = spawn_sync.spawn_sync(
        command,
        &["auth", "status"],
        SyncOptions {
            stdio: SyncStdio::Output,
            utf8: true,
            shell: Some(platform == "win32"),
            timeout: f64::from(AUTH_STATUS_TIMEOUT_MS),
        },
    )?;

    if let Some(error) = &result.error {
        if error.code.as_deref() == Some("ETIMEDOUT") {
            let seconds = AUTH_STATUS_TIMEOUT_MS / 1000;
            return Ok(failed(
                ClaudeCliUnavailable,
                &format!(
                    "Claude CLI did not answer `claude auth status` within {seconds}s. Run `claude setup-token`, paste the generated token, or switch Claude to API-key mode."
                ),
            ));
        }
        return Ok(failed(
            ClaudeCliUnavailable,
            "Claude CLI is not available on this machine. Run `claude auth login --claudeai`, then `claude setup-token`, paste the generated token, or switch Claude to API-key mode.",
        ));
    }

    if result.status != Some(0) {
        return Ok(failed(
            InvalidAuthStatus,
            "Claude CLI auth status could not be read. Run `claude auth login --claudeai`, then `claude setup-token`, paste the generated token, or switch Claude to API-key mode.",
        ));
    }

    let parsed = result
        .stdout
        .as_deref()
        .and_then(|stdout| json::parse(stdout).ok())
        // `null.loggedIn` throws inside the same `try`.
        .filter(|parsed| !matches!(parsed, Value::Null));
    let Some(parsed) = parsed else {
        return Ok(failed(
            InvalidAuthStatus,
            "Claude CLI auth status returned an unexpected response. Run `claude auth login --claudeai`, then `claude setup-token`, paste the generated token, or switch Claude to API-key mode.",
        ));
    };
    let logged_in = parsed.get("loggedIn").and_then(Value::as_bool) == Some(true);
    let text = |key| parsed.get(key).and_then(Value::as_str).cloned();
    let auth_method = text("authMethod");
    let through_claude_ai = auth_method
        .as_ref()
        .is_some_and(|method| method.to_utf8().as_deref() == Some("claude.ai"));
    let detail = if logged_in && through_claude_ai {
        "Claude subscription login is available on this machine, but Strada needs a Claude auth token. Run `claude setup-token`, paste the generated token, or switch Claude to API-key mode."
    } else {
        NEEDS_TOKEN
    };
    Ok(ClaudeSubscriptionAuthInspection {
        logged_in: Some(logged_in),
        auth_method,
        subscription_type: text("subscriptionType"),
        ..failed(MissingAuthToken, detail)
    })
}

/// An `Err` is what `spawnSync` throws.
pub fn inspect_claude_subscription_auth(
    options: InspectClaudeSubscriptionAuthOptions<'_>,
) -> Result<ClaudeSubscriptionAuthInspection, AppError> {
    let own_env;
    let env = match options.env {
        Some(env) => env,
        None => {
            own_env = process_env();
            &own_env
        }
    };
    let platform = options.platform.unwrap_or_else(process_platform);
    let trimmed = |text: &String| Some(trim(text).to_owned()).filter(|t| !t.is_empty());
    let auth_token = options
        .auth_token
        .as_ref()
        .and_then(trimmed)
        .or_else(|| env.get("ANTHROPIC_AUTH_TOKEN").and_then(trimmed));

    if let Some(auth_token) = auth_token {
        return Ok(ClaudeSubscriptionAuthInspection {
            ok: true,
            auth_token: Some(auth_token),
            detail: "Claude subscription auth token is configured.".to_owned(),
            ..ClaudeSubscriptionAuthInspection::default()
        });
    }

    read_claude_auth_status(options.spawn_sync.unwrap_or(&SystemSpawnSync), &platform)
}
