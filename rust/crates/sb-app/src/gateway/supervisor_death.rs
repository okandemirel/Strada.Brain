//! `gateway/supervisor-death.ts`: what happens when the supervisor gives up. It leaves a marker
//! the next boot reports and, when Telegram is configured, tells each allowed user.

use std::fs;
use std::rc::Rc;

use sb_js::json::{self, Object, Value};
use sb_js::{Regex, is_js_space, number, path, trim};
use sb_log::runtime_paths::Env;
use sb_net::net::{Fetch, RequestInit};
use sb_rt::{AbortController, AbortReason, Task, set_timeout, start};
use sb_security::security::browser_security::FetchBody;

#[derive(Clone, Debug, PartialEq)]
pub struct LastExit {
    pub code: Option<f64>,
    pub signal: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SupervisorDeathReport {
    pub at: String,
    pub restarts: f64,
    pub max_restarts: f64,
    pub last_exit: LastExit,
    pub entry_point: String,
    pub log_hint: String,
}

impl SupervisorDeathReport {
    pub fn to_value(&self) -> Value {
        let mut last = Object::new();
        last.insert(
            "code",
            self.last_exit.code.map_or(Value::Null, Value::Number),
        );
        last.insert(
            "signal",
            self.last_exit
                .signal
                .as_deref()
                .map_or(Value::Null, Value::from),
        );
        let mut report = Object::new();
        report.insert("at", Value::from(self.at.as_str()));
        report.insert("restarts", Value::Number(self.restarts));
        report.insert("maxRestarts", Value::Number(self.max_restarts));
        report.insert("lastExit", Value::Object(last));
        report.insert("entryPoint", Value::from(self.entry_point.as_str()));
        report.insert("logHint", Value::from(self.log_hint.as_str()));
        Value::Object(report)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TelegramTarget {
    pub token: String,
    pub chat_ids: Vec<String>,
}

#[derive(Clone)]
pub struct SupervisorDeathOptions {
    pub marker_path: String,
    pub telegram: Option<TelegramTarget>,
    /// `fetch`.
    pub fetch: Rc<dyn Fetch>,
    pub timeout_ms: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SupervisorDeathOutcome {
    pub marker_written: bool,
    pub telegram_attempted: f64,
    pub telegram_delivered: f64,
}

pub fn describe_supervisor_death(report: &SupervisorDeathReport) -> String {
    let exit = match report.last_exit.signal.as_deref() {
        Some(signal) if !signal.is_empty() => format!("signal {signal}"),
        _ => format!(
            "exit code {}",
            report
                .last_exit
                .code
                .map_or_else(|| "unknown".to_owned(), number::number_to_string)
        ),
    };
    format!(
        "Strada.Brain supervisor stopped at {}: the daemon exited {} times (limit {}), last with {exit}. Nothing is running until a person starts it again. Check {}.",
        report.at,
        number::number_to_string(report.restarts + 1.0),
        number::number_to_string(report.max_restarts),
        report.log_hint
    )
}

/// Telegram user ids from the allowlist (`"1,2, 3"`).
pub fn telegram_chat_ids_from_env(env: &Env) -> Option<TelegramTarget> {
    let token = env.get("TELEGRAM_BOT_TOKEN").map(|t| trim(t));
    let Ok(mut id) = Regex::new(r"^-?\d+$", "") else {
        return None;
    };
    let chat_ids: Vec<String> = env
        .get("ALLOWED_TELEGRAM_USER_IDS")
        .map_or("", String::as_str)
        .split(|c| c == ',' || is_js_space(c))
        .map(trim)
        .filter(|s| id.test(s).unwrap_or(false))
        .map(str::to_owned)
        .collect();
    let token = token.filter(|t| !t.is_empty())?;
    (!chat_ids.is_empty()).then(|| TelegramTarget {
        token: token.to_owned(),
        chat_ids,
    })
}

fn write_marker(report: &SupervisorDeathReport, marker_path: &str) -> Option<()> {
    fs::create_dir_all(path::dirname(marker_path)).ok()?;
    let text = json::stringify_pretty(&report.to_value(), "  ").ok()?;
    let tmp = format!("{marker_path}.{}.tmp", std::process::id());
    crate::core::crash::point("write", &tmp);
    fs::write(&tmp, text).ok()?;
    crate::core::crash::point("rename", marker_path);
    fs::rename(&tmp, marker_path).ok()
}

pub fn announce_supervisor_death(
    report: SupervisorDeathReport,
    options: SupervisorDeathOptions,
) -> Task<SupervisorDeathOutcome> {
    start(async move {
        let marker_written = write_marker(&report, &options.marker_path).is_some();
        let (mut attempted, mut delivered) = (0.0, 0.0);
        if let Some(telegram) = &options.telegram {
            let text = describe_supervisor_death(&report);
            for chat_id in &telegram.chat_ids {
                attempted += 1.0;
                let controller = AbortController::new();
                let abort = controller.clone();
                let timer = set_timeout(options.timeout_ms.unwrap_or(5_000.0), move || {
                    abort.abort(AbortReason::Aborted);
                });
                let mut body = Object::new();
                body.insert("chat_id", Value::from(chat_id.as_str()));
                body.insert("text", Value::from(text.as_str()));
                if let Ok(body) = json::stringify(&Value::Object(body)) {
                    let sent = options
                        .fetch
                        .fetch(
                            &format!("https://api.telegram.org/bot{}/sendMessage", telegram.token),
                            RequestInit {
                                method: Some("POST".to_owned()),
                                headers: vec![(
                                    "Content-Type".to_owned(),
                                    "application/json".to_owned(),
                                )],
                                body: Some(FetchBody::Text(body)),
                                signal: Some(controller.signal().clone()),
                                manual_redirect: false,
                            },
                        )
                        .await;
                    // One chat failing must not stop the others.
                    if sent.is_ok_and(|response| response.ok()) {
                        delivered += 1.0;
                    }
                }
                timer.clear();
            }
        }
        SupervisorDeathOutcome {
            marker_written,
            telegram_attempted: attempted,
            telegram_delivered: delivered,
        }
    })
}
