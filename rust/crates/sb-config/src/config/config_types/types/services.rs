//! The dashboards, Prometheus and model intelligence.

#[derive(Clone, Debug, PartialEq)]
pub struct DashboardConfig {
    pub enabled: bool,
    pub port: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrometheusConfig {
    pub enabled: bool,
    pub port: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WebSocketDashboardConfig {
    pub enabled: bool,
    pub port: f64,
    pub auth_token: Option<String>,
    pub allowed_origins: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelIntelligenceConfig {
    pub enabled: bool,
    pub refresh_hours: f64,
    pub db_path: String,
    pub provider_sources_path: String,
}
