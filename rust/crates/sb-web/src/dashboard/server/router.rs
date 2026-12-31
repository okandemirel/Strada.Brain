//! `start`, the route table and `stop`.

use std::rc::{Rc, Weak};

use sb_contracts::AppError;
use sb_js::json::Value;
use sb_log::{Meta, get_logger_safe};
use sb_rt::{next_tick, process_uptime, start};
use sb_security::security::host_validation::{HostCheckOptions, is_allowed_host_header};

use super::super::canvas_routes::handle_canvas_route;
use super::super::change_review_routes::{CHANGE_REVIEW_ROUTE_PREFIX, handle_change_review_route};
use super::super::listener::Listener;
use super::super::monitor_routes::{MonitorTaskManager, MonitorTaskRecord, handle_monitor_route};
use super::super::project_history_routes::handle_project_history_routes;
use super::super::reply::reject_host;
use super::super::server_daemon_control_routes::handle_daemon_control_routes;
use super::super::server_daemon_routes::handle_daemon_routes;
use super::super::server_mcp_routes::handle_mcp_routes;
use super::super::server_personality_routes::handle_personality_routes;
use super::super::server_provider_routes::handle_provider_routes;
use super::super::server_settings_routes::handle_settings_routes;
use super::super::server_skills_routes::handle_skills_routes;
use super::super::server_system_routes::handle_system_routes;
use super::super::server_types::{
    DashboardTaskManager, NO_CACHE_HEADERS, RouteContext, object, send_json, send_json_error,
};
use super::super::server_vault_routes::handle_vault_routes;
use super::super::workspace_routes::handle_workspace_route;
use super::DashboardServer;
use super::assets::{DASHBOARD_HTML, SCRIPT_HASH};
use super::config_redaction::mask_sensitive_config;
use super::health::timestamp;
use crate::channels::web::transport::http::{Exchange, ListenError, Server};

/// What `start` rejects with.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error(transparent)]
    Listen(#[from] ListenError),
    #[error(transparent)]
    Credential(#[from] sb_instance::core::operator_credential::CredentialError),
}

/// The monitor routes' view of the task manager.
struct MonitorTasks(Rc<dyn DashboardTaskManager>);

fn records(tasks: Vec<sb_contracts::tasks::types::Task>) -> Vec<MonitorTaskRecord> {
    tasks
        .into_iter()
        .map(|task| MonitorTaskRecord {
            id: task.id.to_string(),
            chat_id: task.chat_id,
            channel_type: task.channel_type,
            user_id: task.user_id,
            title: task.title,
            status: task.status.as_str().to_owned(),
            created_at: task.created_at,
            updated_at: task.updated_at,
            completed_at: task.completed_at,
            result: task.result,
            error: task.error,
        })
        .collect()
}

impl MonitorTaskManager for MonitorTasks {
    fn list_all_active_tasks(&self) -> Result<Vec<MonitorTaskRecord>, AppError> {
        self.0.list_all_active_tasks().map(records)
    }

    fn list_recoverable_tasks(&self, limit: f64) -> Result<Vec<MonitorTaskRecord>, AppError> {
        self.0.list_recoverable_tasks(limit).map(records)
    }
}

/// The answer for a request whose handler threw: 400 when the URL itself did not decode,
/// 500 otherwise.
pub(in crate::dashboard) fn answer_dispatch_failure(ex: &Exchange, error: &AppError) {
    let url = ex.req.url.as_str();
    let meta: Meta = [
        ("method", Value::from(ex.req.method.as_str())),
        ("path", url.split('?').next().unwrap_or(url).into()),
        ("error", error.message.as_str().into()),
    ]
    .into_iter()
    .collect();
    let _ = get_logger_safe().warn("Dashboard request handler threw", Some(meta));
    if ex.res.headers_sent() {
        ex.res.end(b"");
    } else if error.name == "URIError" {
        send_json_error(&ex.res, 400, "Bad Request");
    } else {
        send_json_error(&ex.res, 500, "Internal Server Error");
    }
}

fn plain(ex: &Exchange, status: u16, content_type: &str, body: &str) {
    let head = [("Content-Type".to_owned(), content_type.to_owned())];
    // A constant header cannot be refused.
    let _ = ex.res.write_head(status, &head);
    ex.res.end(body.as_bytes());
}

impl DashboardServer {
    fn dispatch(&self, ex: &Exchange) -> Result<(), AppError> {
        let url = ex.req.url.as_str();
        let method = ex.req.method.as_str();
        let res = &ex.res;

        // A Host this deployment does not answer for is refused before anything else.
        let options = HostCheckOptions {
            allowed_hosts: self.0.allowed_hosts.clone(),
            ..HostCheckOptions::default()
        };
        if !is_allowed_host_header(ex.req.header("host").as_deref(), &options) {
            reject_host(res);
            return Ok(());
        }

        let csp = format!(
            "default-src 'self'; script-src 'sha256-{}'; style-src 'unsafe-inline'; connect-src 'self'; img-src 'none'; frame-ancestors 'none'",
            *SCRIPT_HASH
        );
        res.set_header("Content-Security-Policy", &csp);
        res.set_header("X-Content-Type-Options", "nosniff");
        res.set_header("X-Frame-Options", "DENY");
        res.set_header("X-XSS-Protection", "1; mode=block");
        res.set_header("Referrer-Policy", "no-referrer");
        if url.starts_with("/api/") || url == "/health" || url == "/ready" {
            for (name, value) in NO_CACHE_HEADERS {
                res.set_header(name, value);
            }
        }

        let is_api = url.starts_with("/api/");
        // The webhook route authenticates itself. Matched exactly, not by prefix.
        let is_webhook =
            method == "POST" && (url == "/api/webhook" || url.starts_with("/api/webhook?"));
        let is_mutable = is_api && !matches!(method, "GET" | "HEAD" | "OPTIONS") && !is_webhook;
        let is_operator = is_api && self.is_local_operator_request(&ex.req, method, url);
        let has_token = self.0.dashboard_token.is_some();

        if is_api && has_token && !is_webhook && !is_operator && !self.require_dashboard_auth(ex) {
            return Ok(());
        }
        // Without a token, a mutation still needs a trusted same-origin request.
        if is_mutable && !has_token && !is_operator && !self.require_trusted_dashboard_mutation(ex)
        {
            return Ok(());
        }
        if is_mutable && !is_operator && !self.require_instance_ownership(ex, url, method) {
            return Ok(());
        }

        if url == "/health" {
            let body = object([
                ("status", "ok".into()),
                ("timestamp", timestamp()),
                ("channel", "dashboard".into()),
                ("uptime", process_uptime().into()),
                ("clients", self.0.metrics.get_active_sessions().into()),
            ]);
            send_json(res, &body, 200);
            return Ok(());
        }
        if url == "/ready" {
            let (status, body) = self.check_readiness();
            send_json(res, &body, status);
            return Ok(());
        }
        if !is_api && url == "/" {
            plain(ex, 200, "text/html; charset=utf-8", &DASHBOARD_HTML);
            return Ok(());
        }

        let ctx = Rc::new(self.build_route_context());
        if !self.route(url, method, ex, &ctx)? {
            plain(ex, 404, "text/plain", "Not Found");
        }
        Ok(())
    }

    /// The route groups, in the original's order. True when one took the request.
    fn route(
        &self,
        url: &str,
        method: &str,
        ex: &Exchange,
        ctx: &Rc<RouteContext>,
    ) -> Result<bool, AppError> {
        if handle_system_routes(url, method, ex, ctx, mask_sensitive_config)?
            || handle_daemon_routes(url, method, ex, ctx)?
            || handle_daemon_control_routes(url, method, ex, ctx)?
            || handle_provider_routes(url, method, ex, ctx)?
            || handle_personality_routes(url, method, ex, ctx)?
            || handle_vault_routes(url, method, ex, ctx)?
            || handle_skills_routes(url, method, ex, ctx)?
            || handle_settings_routes(url, method, ex, ctx)?
            || handle_mcp_routes(url, method, ex, ctx)?
        {
            return Ok(true);
        }
        // Owner list W10-08: the monitor endpoints.
        if url.starts_with("/api/monitor") {
            let tasks: Option<Rc<dyn MonitorTaskManager>> = ctx
                .task_manager
                .clone()
                .map(|t| Rc::new(MonitorTasks(t)) as Rc<dyn MonitorTaskManager>);
            if handle_monitor_route(
                url,
                method,
                ex,
                ctx.goal_storage.as_ref(),
                tasks.as_ref(),
                ctx.workspace_bus.as_ref(),
                &ctx.monitor_activity_log,
            )? {
                return Ok(true);
            }
        }
        if url.starts_with("/api/canvas")
            && handle_canvas_route(url, method, ex, ctx.canvas_storage.as_ref())
        {
            return Ok(true);
        }
        // Before the file explorer routes, which answer 404 for the rest of /api/workspace.
        if url.starts_with(CHANGE_REVIEW_ROUTE_PREFIX)
            && handle_change_review_route(url, method, ex, ctx)
        {
            return Ok(true);
        }
        // Owner list W10-09: the project history.
        if handle_project_history_routes(url, method, ex, ctx) {
            return Ok(true);
        }
        Ok(url.starts_with("/api/workspace")
            && handle_workspace_route(url, method, ex, ctx.project_root.as_deref()))
    }

    /// Listens, then publishes the operator credential.
    pub async fn start(&self) -> Result<(), StartError> {
        let this: Weak<_> = Rc::downgrade(&self.0);
        let on_request = Rc::new(move |ex: Exchange| {
            let Some(server) = this.upgrade().map(DashboardServer) else {
                ex.res.destroy();
                return;
            };
            if let Err(error) = server.dispatch(&ex) {
                answer_dispatch_failure(&ex, &error);
            }
        });
        let (port, host) = (self.0.port, self.0.bind_host.clone());
        self.0
            .slot
            .listen(|| Server::listen_without_upgrade(port, &host, on_request))
            .await?;
        let logger = get_logger_safe();
        let running = format!(
            "Dashboard running at http://{}:{}",
            self.0.bind_host, self.0.port
        );
        let _ = logger.info(running.as_str(), None);
        if self.0.dashboard_token.is_none() {
            let _ = logger.warn(
                "Dashboard started WITHOUT an auth token: mutable /api/* routes are protected only by same-origin checks. Set WEBSOCKET_DASHBOARD_AUTH_TOKEN to require bearer authentication.",
                None,
            );
        }
        start(self.clone().publish_operator_credential()).await?;
        Ok(())
    }

    /// Withdraws the credential and closes the listener. Connections in use are left to
    /// finish.
    pub async fn stop(&self) {
        self.unwire_vault_updates();
        start(self.clone().withdraw_operator_credential()).await;
        match self.0.slot.take() {
            Listener::Closed => {}
            Listener::Silent => next_tick().await,
            Listener::Up(server) => {
                let closed = server.close();
                if closed.is_settled() {
                    next_tick().await;
                } else {
                    closed.await;
                }
            }
        }
    }
}
