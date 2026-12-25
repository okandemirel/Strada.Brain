//! The fields of dashboard, WebSocket dashboard and Prometheus.

use sb_js::zod::{self, Schema};

use super::super::parse::{bool_from_string, comma_list, port};

pub(super) fn fields() -> Vec<(&'static str, Schema)> {
    vec![
        ("dashboardEnabled", bool_from_string(false)),
        ("dashboardPort", port().prefault("3100")),
        ("websocketDashboardEnabled", bool_from_string(false)),
        ("websocketDashboardPort", port().prefault("3101")),
        ("websocketDashboardAuthToken", zod::string().optional()),
        ("websocketDashboardAllowedOrigins", comma_list().optional()),
        ("prometheusEnabled", bool_from_string(false)),
        ("prometheusPort", port().prefault("9090")),
    ]
}
