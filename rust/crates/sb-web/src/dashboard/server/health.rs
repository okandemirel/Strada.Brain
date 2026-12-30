//! Liveness and readiness.

use sb_contracts::memory::manager::IndexHealth;
use sb_js::json::{Object, Value};
use sb_rt::date_now;

use super::super::server_types::object;
use super::DashboardServer;

/// One check of `/ready`.
struct Check {
    status: &'static str,
    detail: Option<sb_js::JsString>,
}

impl Check {
    fn new(status: &'static str, detail: impl Into<sb_js::JsString>) -> Self {
        Check {
            status,
            detail: Some(detail.into()),
        }
    }

    fn to_value(&self) -> Value {
        let mut out = Object::new();
        out.insert("status", self.status);
        if let Some(detail) = &self.detail {
            out.insert("detail", detail.clone());
        }
        Value::Object(out)
    }
}

pub(super) fn timestamp() -> Value {
    sb_js::date::to_iso_string(date_now())
        .unwrap_or_default()
        .into()
}

impl DashboardServer {
    /// The HTTP status and body of `/ready`.
    pub(super) fn check_readiness(&self) -> (u16, Value) {
        let uptime = date_now() - self.0.metrics.get_start_time();
        let memory = self.check_memory();
        let channel = self.check_channel();
        let any = |status| memory.status == status || channel.status == status;
        let (status, code) = if any("error") {
            ("not_ready", 503)
        } else if any("degraded") {
            ("degraded", 207)
        } else {
            ("ready", 200)
        };
        let checks = object([
            ("memory", memory.to_value()),
            ("channel", channel.to_value()),
            ("uptime", uptime.into()),
        ]);
        let body = object([
            ("status", status.into()),
            ("checks", checks),
            ("timestamp", timestamp()),
        ]);
        (code, body)
    }

    fn check_memory(&self) -> Check {
        let manager = self.0.services.borrow().memory_manager.clone();
        // Memory is optional; not having it is fine.
        let Some(manager) = manager else {
            return Check::new("ok", "Memory system not configured");
        };
        let Ok(health) = manager.get_health() else {
            return Check::new("error", "Failed to query memory health");
        };
        if !health.healthy {
            let mut detail = sb_js::JsString::from("Memory unhealthy: ");
            for (at, issue) in health.issues.iter().enumerate() {
                if at > 0 {
                    detail.push_str(", ");
                }
                detail.push(issue);
            }
            return Check::new("error", detail);
        }
        match health.index_health {
            IndexHealth::Critical => Check::new("error", "Memory index in critical state"),
            IndexHealth::Degraded => Check::new("degraded", "Memory index degraded"),
            _ => Check {
                status: "ok",
                detail: None,
            },
        }
    }

    fn check_channel(&self) -> Check {
        let channel = self.0.services.borrow().channel.clone();
        let Some(channel) = channel else {
            return Check::new("ok", "No channel registered");
        };
        let name = channel.name();
        match channel.is_healthy() {
            true => Check::new("ok", format!("Channel '{name}' connected")),
            false => Check::new("error", format!("Channel '{name}' is not healthy")),
        }
    }
}
