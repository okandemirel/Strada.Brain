//! The dashboards and Prometheus.

use super::Fields;
use crate::config::config_types::types::services::{
    DashboardConfig, PrometheusConfig, WebSocketDashboardConfig,
};

pub(super) fn dashboard(f: &Fields) -> DashboardConfig {
    DashboardConfig {
        enabled: f.flag("dashboardEnabled"),
        port: f.num("dashboardPort"),
    }
}

pub(super) fn websocket_dashboard(f: &Fields) -> WebSocketDashboardConfig {
    WebSocketDashboardConfig {
        enabled: f.flag("websocketDashboardEnabled"),
        port: f.num("websocketDashboardPort"),
        auth_token: f.opt("websocketDashboardAuthToken"),
        allowed_origins: f.opt_strings("websocketDashboardAllowedOrigins"),
    }
}

pub(super) fn prometheus(f: &Fields) -> PrometheusConfig {
    PrometheusConfig {
        enabled: f.flag("prometheusEnabled"),
        port: f.num("prometheusPort"),
    }
}
