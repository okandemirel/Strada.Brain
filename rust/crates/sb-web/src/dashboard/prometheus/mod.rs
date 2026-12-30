//! `dashboard/prometheus.ts`: the `/metrics` endpoint.

mod plugins;
mod process;
pub mod registry;
mod timing;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use sb_config::config::bind_host::resolve_bind_host;
use sb_config::config::config::ConfigError;
use sb_js::json::{self, Object, Value};
use sb_log::runtime_paths::Env;
use sb_log::{Meta, get_logger_safe};
use sb_records::dashboard::metrics::{MemoryStats, MetricsCollector};
use sb_rt::{Task, next_tick, start, yield_now};
use sb_security::security::host_validation::{
    HostCheckOptions, is_allowed_host_header, resolve_allowed_hosts,
};

use self::plugins::PluginsLoaded;
use self::process::{ProcessMetrics, resident_bytes};
use self::registry::{CONTENT_TYPE, Histogram, Kind, Metric, NotANumber, Scalar};
use self::timing::Timing;
use super::plugins_stats::GetPluginsStats;
use super::reply::{answer, reject_host};
use crate::channels::web::transport::http::{Exchange, Server};

const PROMETHEUS_INFO_HTML: &str = include_str!("info.html");

/// What a scrape fails with.
#[derive(Clone, Debug, thiserror::Error)]
pub enum ScrapeError {
    /// What `getMemoryStats` threw.
    #[error("{0}")]
    MemoryStats(String),
    #[error(transparent)]
    NotANumber(#[from] NotANumber),
}

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("options.port should be >= 0 and < 65536. Received type number ({}).",
        sb_js::number::number_to_string(*.0))]
    Port(f64),
    #[error("{0}")]
    Listen(String),
}

/// `getMemoryStats`, which may throw.
pub type GetMemoryStats = Rc<dyn Fn() -> Result<Option<MemoryStats>, String>>;

/// The constructor's arguments.
pub struct PrometheusOptions {
    pub port: f64,
    pub metrics: Rc<MetricsCollector>,
    pub get_memory_stats: GetMemoryStats,
    pub get_plugins_stats: Option<GetPluginsStats>,
    /// `BIND_HOST`'s when absent.
    pub bind_host: Option<String>,
    /// Extra Host names to serve; `HTTP_ALLOWED_HOSTS`'s when absent.
    pub allowed_hosts: Option<Vec<String>>,
}

struct Counters {
    messages: Rc<Scalar>,
    tool_calls: Rc<Scalar>,
    tool_errors: Rc<Scalar>,
    tokens: Rc<Scalar>,
}

struct Inner {
    port: f64,
    bind_host: String,
    allowed_hosts: Vec<String>,
    metrics: Rc<MetricsCollector>,
    get_memory_stats: GetMemoryStats,
    server: RefCell<Option<Server>>,
    registry: Vec<Metric>,
    process: ProcessMetrics,
    counters: Counters,
    active_sessions: Rc<Scalar>,
    memory_usage: Rc<Scalar>,
    plugins: PluginsLoaded,
    timing: Timing,
    /// The last snapshot value folded into each counter, so a scrape advances by the difference.
    counter_high_water: RefCell<HashMap<String, f64>>,
}

/// Clones are the same exporter.
#[derive(Clone)]
pub struct PrometheusMetrics(Rc<Inner>);

/// The names every object inherits: `toolErrorCounts[tool] ?? 0` finds them.
const OBJECT_PROTOTYPE: [&str; 12] = [
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
    "__proto__",
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
];

fn counter(registry: &mut Vec<Metric>, name: &'static str, help: &'static str) -> Rc<Scalar> {
    let scalar = Scalar::new(Kind::Counter, name, help, true);
    registry.push(Metric::Scalar(scalar.clone()));
    scalar
}

impl PrometheusMetrics {
    pub fn new(options: PrometheusOptions, env: &Env) -> Result<Self, ConfigError> {
        let bind_host = match options.bind_host {
            Some(host) => host,
            None => resolve_bind_host(env)?,
        };
        let allowed_hosts = options
            .allowed_hosts
            .unwrap_or_else(|| resolve_allowed_hosts(|name| env.get(name).cloned()));

        let mut registry = Vec::new();
        let process = ProcessMetrics::register(&mut registry);
        let counters = Counters {
            messages: counter(
                &mut registry,
                "strada_messages_total",
                "Total number of messages processed",
            ),
            tool_calls: counter(
                &mut registry,
                "strada_tool_calls_total",
                "Total number of tool calls",
            ),
            tool_errors: counter(
                &mut registry,
                "strada_tool_errors_total",
                "Total number of tool call errors",
            ),
            tokens: counter(
                &mut registry,
                "strada_tokens_total",
                "Total number of tokens used",
            ),
        };
        let active_sessions = Scalar::new(
            Kind::Gauge,
            "strada_active_sessions",
            "Number of active sessions",
            false,
        );
        let memory_usage = Scalar::new(
            Kind::Gauge,
            "strada_memory_usage_bytes",
            "Memory usage in bytes",
            true,
        );
        registry.push(Metric::Scalar(active_sessions.clone()));
        registry.push(Metric::Scalar(memory_usage.clone()));
        let plugins = PluginsLoaded::register(&mut registry, options.get_plugins_stats);
        let timing = Timing::new();
        let tool_duration = Histogram::new(
            "strada_tool_duration_seconds",
            "Tool execution duration in seconds",
            &[
                0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0,
            ],
        );
        for histogram in [
            &timing.request,
            &tool_duration,
            &timing.llm,
            &timing.message,
        ] {
            registry.push(Metric::Histogram(histogram.clone()));
        }

        // Histograms need each observation, not a periodic total.
        let errors = counters.tool_errors.clone();
        options
            .metrics
            .set_tool_call_observer(Some(Rc::new(move |tool, duration_ms, success| {
                tool_duration
                    .observe(&[("tool", tool)], duration_ms / 1000.0)
                    .map_err(|error| error.to_string())?;
                if !success {
                    errors
                        .inc(&[("tool", tool)], 0.0)
                        .map_err(|error| error.to_string())?;
                }
                Ok(())
            })));

        Ok(Self(Rc::new(Inner {
            port: options.port,
            bind_host,
            allowed_hosts,
            metrics: options.metrics,
            get_memory_stats: options.get_memory_stats,
            server: RefCell::default(),
            registry,
            process,
            counters,
            active_sessions,
            memory_usage,
            plugins,
            timing,
            counter_high_water: RefCell::default(),
        })))
    }

    pub async fn start(&self) -> Result<(), StartError> {
        if self.0.server.borrow().is_some() {
            return Ok(());
        }
        let port = self.0.port;
        if !((0.0..65_536.0).contains(&port) && port.fract() == 0.0) {
            yield_now().await;
            return Err(StartError::Port(port));
        }
        let exporter = self.clone();
        let listening = Server::listen_without_upgrade(
            port as u16,
            &self.0.bind_host,
            Rc::new(move |exchange| exporter.serve(exchange)),
        );
        let server = match listening {
            Ok(server) => server,
            Err(error) => {
                next_tick().await;
                return Err(StartError::Listen(error.0));
            }
        };
        *self.0.server.borrow_mut() = Some(server);
        next_tick().await;
        if self.0.server.borrow().is_none() {
            // Stopped before `listening`, which then never comes.
            Task::<()>::pending().await;
        }
        let _ = get_logger_safe().info(
            format!(
                "Prometheus metrics server running at http://{}:{}/metrics",
                self.0.bind_host,
                sb_js::number::number_to_string(port)
            ),
            None,
        );
        Ok(())
    }

    /// One scrape or probe request, a failure of which is answered as a 500.
    fn serve(&self, exchange: Exchange) {
        let exporter = self.clone();
        drop(start(async move {
            let res = exchange.res.clone();
            if let Err(error) = exporter.handle_request(exchange).await {
                let mut meta = Meta::new();
                meta.insert("error", error.to_string().as_str());
                let _ = get_logger_safe().warn("Prometheus request failed", Some(meta));
                if res.headers_sent() {
                    res.destroy();
                } else {
                    answer(&res, 500, "text/plain", "Internal Server Error");
                }
            }
        }));
    }

    async fn handle_request(&self, exchange: Exchange) -> Result<(), ScrapeError> {
        let Exchange { req, res, .. } = exchange;
        let options = HostCheckOptions {
            allowed_hosts: self.0.allowed_hosts.clone(),
            trusted_origins: Vec::new(),
        };
        if !is_allowed_host_header(req.header("host").as_deref(), &options) {
            reject_host(&res);
            return Ok(());
        }
        match req.url.as_str() {
            "/metrics" => {
                // Serialized before a status is sent, so that a failure can still be a 500.
                let body = self.get_metrics().await?;
                answer(&res, 200, CONTENT_TYPE, &body);
            }
            "/health" => {
                let mut body = Object::new();
                body.insert("status", "ok");
                body.insert("prometheus", true);
                body.insert("metricsEndpoint", "/metrics");
                let body = json::stringify(&Value::Object(body)).unwrap_or_default();
                answer(&res, 200, "application/json", &body);
            }
            "/" => answer(&res, 200, "text/html; charset=utf-8", PROMETHEUS_INFO_HTML),
            _ => answer(&res, 404, "text/plain", "Not Found"),
        }
        Ok(())
    }

    pub async fn stop(&self) {
        let Some(server) = self.0.server.borrow_mut().take() else {
            return;
        };
        let closed = server.close();
        server.close_all_connections();
        closed.await;
    }

    fn update_dynamic_metrics(&self) -> Result<(), ScrapeError> {
        let stats = (self.0.get_memory_stats)().map_err(ScrapeError::MemoryStats)?;
        let snapshot = self.0.metrics.get_snapshot(stats);
        self.sync_counters(
            snapshot.total_messages,
            (snapshot.total_tokens.input, snapshot.total_tokens.output),
            &snapshot.tool_call_counts,
            &snapshot.tool_error_counts,
        )?;
        self.0.active_sessions.set(&[], snapshot.active_sessions);
        // `heap_total` and `heap_used` are V8's, and `external` is V8's too and is 0 here.
        let resident = resident_bytes().unwrap_or(0.0);
        self.0.memory_usage.set(&[("type", "rss")], resident);
        self.0.memory_usage.set(&[("type", "external")], 0.0);
        self.0.plugins.update();
        Ok(())
    }

    /// Brings the counters up to date from the collector's totals: they only ever rise, so each
    /// advances by what was added since the last scrape.
    fn sync_counters(
        &self,
        messages: f64,
        (input, output): (f64, f64),
        calls: &Object,
        errors: &Object,
    ) -> Result<(), NotANumber> {
        let counters = &self.0.counters;
        // The collector counts a message as it arrives, so nothing says how it ended.
        self.advance(messages, "messages", |d| {
            counters.messages.inc(&[("status", "received")], d)
        })?;
        for (current, kind) in [(input, "input"), (output, "output")] {
            self.advance(current, &format!("tokens:{kind}"), |d| {
                counters.tokens.inc(&[("type", kind)], d)?;
                counters.tokens.inc(&[("type", "total")], d)
            })?;
        }
        for (name, count) in calls.iter() {
            let tool = name.to_string_lossy();
            let count = count.as_number().unwrap_or(f64::NAN);
            // An inherited value is no number, and arithmetic on it is `NaN`.
            let error_count = match errors.get(name) {
                Some(value) => value.as_number().unwrap_or(f64::NAN),
                None if OBJECT_PROTOTYPE.contains(&tool.as_str()) => f64::NAN,
                None => 0.0,
            };
            self.advance(error_count, &format!("toolerr:{tool}"), |d| {
                counters.tool_errors.inc(&[("tool", &tool)], d)?;
                let labels = [("tool", tool.as_str()), ("status", "error")];
                counters.tool_calls.inc(&labels, d)
            })?;
            self.advance(count - error_count, &format!("toolok:{tool}"), |d| {
                let labels = [("tool", tool.as_str()), ("status", "success")];
                counters.tool_calls.inc(&labels, d)
            })?;
        }
        Ok(())
    }

    fn advance(
        &self,
        current: f64,
        key: &str,
        apply: impl FnOnce(f64) -> Result<(), NotANumber>,
    ) -> Result<(), NotANumber> {
        let previous = self.0.counter_high_water.borrow().get(key).copied();
        let delta = current - previous.unwrap_or(0.0);
        // A fall means the collector was reset: start again from there.
        if delta > 0.0 {
            apply(delta)?;
        }
        if delta != 0.0 {
            let mut marks = self.0.counter_high_water.borrow_mut();
            marks.insert(key.to_owned(), current);
        }
        Ok(())
    }

    /// The metrics text: brought up to date at the call, ready a turn later.
    pub fn get_metrics(&self) -> Task<Result<String, ScrapeError>> {
        let body = self.update_dynamic_metrics().map(|()| {
            self.0.process.collect();
            registry::render(&self.0.registry)
        });
        start(async move {
            yield_now().await;
            body
        })
    }

    /// `server.address().address`, while listening.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn test_address(&self) -> Option<std::net::IpAddr> {
        self.0.server.borrow().as_ref().map(Server::address)
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub fn test_port(&self) -> Option<u16> {
        self.0.server.borrow().as_ref().map(Server::port)
    }
}
