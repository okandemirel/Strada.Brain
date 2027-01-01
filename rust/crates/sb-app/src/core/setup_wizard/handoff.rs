//! The hand-off after a save: the status the browser reads, and the one-shot completion.

use sb_config::common::setup_state::{
    SetupStatusTransition, build_setup_retry_href, get_setup_status_detail, transition_setup_status,
};
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_js::{JsString, inspect_js, len16};
use sb_rt::Task;
use sb_values::common::setup_contract::{
    PostSetupBootstrap, SetupProviderFailure, SetupStatusResponse,
};

use super::SetupWizard;

/// One member of the detail a lifecycle line shows.
pub(super) enum Detail<'a> {
    Text(Option<&'a str>),
    Number(f64),
}

/// `util.inspect` of a member's text: a long one is written a line at a time, a very long one is
/// cut.
fn inspected(text: &str) -> String {
    /// `breakLength` less the indentation and 4.
    const ONE_PIECE: usize = 74;
    const MOST: usize = 10_000;
    let text = JsString::from(text);
    let units = text.units();
    let shown = units.get(..MOST).unwrap_or(units);
    let quoted = |piece: &[u16]| inspect_js(&JsString::from_units(piece.to_vec()));
    let mut out = if shown.len() > ONE_PIECE {
        let pieces = shown.split_inclusive(|&u| u == u16::from(b'\n'));
        pieces.map(quoted).collect::<Vec<_>>().join(" +\n    ")
    } else {
        quoted(shown)
    };
    let more = units.len() - shown.len();
    if more > 0 {
        let plural = if more > 1 { "s" } else { "" };
        out.push_str(&format!("... {more} more character{plural}"));
    }
    out
}

/// `console.log(`[setup] ${event}`, detail)`: the object as `util.inspect` writes it, on one line
/// while it fits in 80 columns.
fn lifecycle_line(event: &str, detail: &[(&str, Detail<'_>)]) -> String {
    let entries: Vec<String> = detail
        .iter()
        .map(|(key, value)| match value {
            Detail::Text(Some(text)) => format!("{key}: {}", inspected(text)),
            Detail::Text(None) => format!("{key}: undefined"),
            Detail::Number(n) => format!("{key}: {}", number_to_string(*n)),
        })
        .collect();
    let width: usize = 2 * entries.len() + 11 + entries.iter().map(|e| len16(e)).sum::<usize>();
    let one_line = width <= 80 && !entries.iter().any(|e| e.contains('\n'));
    let body = if one_line {
        format!("{{ {} }}", entries.join(", "))
    } else {
        format!("{{\n  {}\n}}", entries.join(",\n  "))
    };
    format!("[setup] {event} {body}")
}

fn failures(list: &[SetupProviderFailure]) -> Value {
    Value::Array(
        list.iter()
            .map(|failure| {
                let mut out = Object::new();
                out.insert("providerId", failure.provider_id.as_str());
                out.insert("providerName", failure.provider_name.as_str());
                out.insert("detail", failure.detail.as_str());
                Value::Object(out)
            })
            .collect(),
    )
}

pub(super) fn bootstrap_value(bootstrap: &PostSetupBootstrap) -> Value {
    let mut out = Object::new();
    out.insert("language", bootstrap.language.as_str());
    if let Some(autonomy) = &bootstrap.autonomy {
        let mut inner = Object::new();
        inner.insert("enabled", Value::Bool(autonomy.enabled));
        if let Some(hours) = autonomy.hours {
            inner.insert("hours", Value::Number(hours));
        }
        out.insert("autonomy", Value::Object(inner));
    }
    Value::Object(out)
}

/// The status as `JSON.stringify` writes it: no member that is `undefined`.
pub(super) fn status_value(status: &SetupStatusResponse) -> Value {
    let mut out = Object::new();
    out.insert("state", status.state.as_str());
    if let Some(detail) = &status.detail {
        out.insert("detail", detail.as_str());
    }
    if let Some(url) = &status.ready_url {
        out.insert("readyUrl", url.as_str());
    }
    if let Some(list) = &status.provider_failures {
        out.insert("providerFailures", failures(list));
    }
    if let Some(list) = &status.provider_warnings {
        out.insert("providerWarnings", failures(list));
    }
    if let Some(bootstrap) = &status.post_setup_bootstrap {
        out.insert("postSetupBootstrap", bootstrap_value(bootstrap));
    }
    Value::Object(out)
}

pub(super) fn provider_failures_value(list: &[SetupProviderFailure]) -> Value {
    failures(list)
}

pub(super) fn render_setup_status_html(status: &SetupStatusResponse) -> String {
    let failed = status.state == "failed";
    let heading = if failed {
        "Strada could not finish starting"
    } else {
        "Configuration saved"
    };
    let primary = get_setup_status_detail(&status.state, status.detail.as_deref());
    let secondary = if failed {
        "Use the link below to reopen setup and fix the failing configuration."
    } else {
        "This page refreshes automatically until the main app is ready. Do not run setup again."
    };
    let refresh_target = status.ready_url.as_deref().unwrap_or("/");
    let refresh = if failed {
        String::new()
    } else {
        format!("    <meta http-equiv=\"refresh\" content=\"1;url={refresh_target}\" />\n")
    };
    let action = if failed {
        format!(
            "<p style=\"margin:16px 0 0;font-size:14px;\"><a href=\"{}\" style=\"color:#58a6ff;\">Re-open setup</a></p>",
            build_setup_retry_href()
        )
    } else {
        String::new()
    };
    format!(
        "<!doctype html>
<html lang=\"en\">
  <head>
    <meta charset=\"utf-8\" />
    <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\" />
{refresh}    <title>Starting Strada</title>
  </head>
  <body style=\"margin:0;font-family:system-ui,-apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;background:#0d1117;color:#f0f6fc;display:flex;min-height:100vh;align-items:center;justify-content:center;\">
    <main style=\"max-width:620px;padding:32px 28px;border:1px solid rgba(240,246,252,0.12);border-radius:18px;background:rgba(22,27,34,0.96);box-shadow:0 24px 80px rgba(0,0,0,0.35);\">
      <h1 style=\"margin:0 0 12px;font-size:30px;line-height:1.2;\">{heading}</h1>
      <p style=\"margin:0 0 12px;font-size:16px;line-height:1.6;color:#c9d1d9;\">
        {primary}
      </p>
      <p style=\"margin:0;font-size:14px;line-height:1.6;color:#8b949e;\">
        {secondary}
      </p>
      {action}
    </main>
  </body>
</html>"
    )
}

impl SetupWizard {
    pub(super) fn log_lifecycle(&self, event: &str, detail: &[(&str, Detail<'_>)]) {
        let vitest = self.0.deps.env.borrow().get("VITEST").cloned();
        if vitest.is_some_and(|v| v == "true") {
            return;
        }
        (self.0.deps.log)(&lifecycle_line(event, detail));
    }

    fn transition(&self, transition: SetupStatusTransition) {
        let next = transition_setup_status(&self.0.status.borrow(), transition);
        *self.0.status.borrow_mut() = next;
    }

    /// A fresh one-shot completion for the next Save.
    pub(super) fn arm_completion(&self) {
        self.0.completion_signaled.set(false);
        *self.0.completion.borrow_mut() = Task::pending();
    }

    pub(super) fn signal_completion(&self) {
        if self.0.completion_signaled.replace(true) {
            return;
        }
        let completion = self.0.completion.borrow().clone();
        completion.settle(());
    }

    pub(super) fn handoff_in_progress(&self) -> bool {
        self.0.status.borrow().state != "collecting"
    }

    pub(super) fn reset_to_collecting(&self) {
        self.transition(SetupStatusTransition::Reset);
    }

    pub(super) fn config_saved(
        &self,
        provider_warnings: Option<Vec<SetupProviderFailure>>,
        post_setup_bootstrap: PostSetupBootstrap,
    ) {
        self.transition(SetupStatusTransition::ConfigSaved {
            detail: Some("Configuration accepted. Starting Strada on this same URL.".to_owned()),
            ready_url: Some(self.0.ready_url.clone()),
            provider_warnings,
            post_setup_bootstrap: Some(post_setup_bootstrap),
        });
    }

    pub fn mark_bootstrap_starting(&self, detail: Option<&str>) {
        self.transition(SetupStatusTransition::BootstrapStarting {
            detail: detail.map(str::to_owned),
            ready_url: Some(self.0.ready_url.clone()),
        });
        let detail = self.0.status.borrow().detail.clone();
        self.log_lifecycle(
            "bootstrap_starting",
            &[
                ("port", Detail::Number(f64::from(self.0.port))),
                ("readyUrl", Detail::Text(Some(&self.0.ready_url))),
                ("detail", Detail::Text(detail.as_deref())),
            ],
        );
    }

    /// `ready_url` defaults to the wizard's own.
    pub fn mark_bootstrap_ready(&self, ready_url: Option<&str>, detail: Option<&str>) {
        let ready_url = ready_url.unwrap_or(&self.0.ready_url).to_owned();
        self.transition(SetupStatusTransition::BootstrapReady {
            ready_url: Some(ready_url.clone()),
            detail: detail.map(str::to_owned),
        });
        let detail = self.0.status.borrow().detail.clone();
        self.log_lifecycle(
            "bootstrap_ready",
            &[
                ("port", Detail::Number(f64::from(self.0.port))),
                ("readyUrl", Detail::Text(Some(&ready_url))),
                ("detail", Detail::Text(detail.as_deref())),
            ],
        );
    }

    pub fn mark_bootstrap_failed(&self, detail: &str) {
        self.transition(SetupStatusTransition::BootstrapFailed {
            detail: detail.to_owned(),
        });
        // The page offers "Re-open setup"; the Save after it must start the app again, so
        // `wait_for_completion` now waits for that Save.
        if self.0.completion_signaled.get() {
            self.arm_completion();
        }
        self.log_lifecycle(
            "bootstrap_failed",
            &[
                ("port", Detail::Number(f64::from(self.0.port))),
                ("readyUrl", Detail::Text(Some(&self.0.ready_url))),
                ("detail", Detail::Text(Some(detail))),
            ],
        );
    }

    /// Keys a save removed from `.env`: the hand-off drops them from the environment too.
    pub fn get_removed_env_keys(&self) -> Vec<String> {
        self.0.removed_env_keys.borrow().clone()
    }

    pub fn get_pending_post_setup_bootstrap(&self) -> Option<PostSetupBootstrap> {
        self.0.status.borrow().post_setup_bootstrap.clone()
    }

    /// Resolves when the person saves the configuration; after a
    /// [`SetupWizard::mark_bootstrap_failed`], when they save again. The server stays up, so that
    /// the browser can keep reading the status.
    pub async fn wait_for_completion(&self) {
        let completion = self.0.completion.borrow().clone();
        completion.await;
    }
}
