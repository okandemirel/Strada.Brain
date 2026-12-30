//! `src/dashboard/server-mcp-routes.test.ts`.

#![allow(clippy::unwrap_used)]

mod common;
mod w10_web3_routes_support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::{AppError, LocalFuture};
use sb_js::json::Value as Json;
use sb_nodehost::core::strada_mcp_tool_loader::StradaMcpRuntimeStatus;
use sb_web::dashboard::server_mcp_routes::handle_mcp_routes;
use sb_web::dashboard::server_types::DashboardToolRegistry;
use serde_json::json;
use w10_web3_routes_support::*;

fn sample_status() -> StradaMcpRuntimeStatus {
    StradaMcpRuntimeStatus {
        installed: true,
        source_path: Some("/Users/secret/path".to_owned()),
        version: Json::from("1.2.3"),
        tool_count: 14,
        resource_count: 3,
        prompt_count: 2,
        bridge_configured: true,
        bridge_connected: true,
        bridge_state: "connected".to_owned(),
        available_tool_count: 12,
        unavailable_tool_count: 2,
        active_editor_port: Some(6400.0),
        active_editor_instance_id: Some("abc".to_owned()),
        active_editor_project_name: Some("MyGame".to_owned()),
        editor_selection_source: Some("discovery".to_owned()),
        editor_discovery_count: 1.0,
        bridge_unavailable_reason: None,
        last_error: None,
        bridge_protocol_version: None,
        bridge_capability_method_count: 0,
        install_source: None,
        refused_copy: None,
    }
}

#[derive(Default)]
struct Registry {
    status: Option<StradaMcpRuntimeStatus>,
    reconnects: Option<Rc<RefCell<Vec<Option<bool>>>>>,
}

impl DashboardToolRegistry for Registry {
    fn get_all_tools(&self) -> Result<Vec<Json>, AppError> {
        Ok(Vec::new())
    }
    fn get_strada_mcp_runtime_status(
        &self,
    ) -> Option<Result<Option<StradaMcpRuntimeStatus>, AppError>> {
        Some(Ok(self.status.clone()))
    }
    fn try_strada_mcp_reconnect(
        &self,
        asked: Option<bool>,
    ) -> Option<LocalFuture<'static, Result<bool, AppError>>> {
        self.reconnects.as_ref().map(|calls| {
            calls.borrow_mut().push(asked);
            Box::pin(std::future::ready(Ok(true))) as LocalFuture<'static, _>
        })
    }
}

fn routes(registry: Option<Registry>) -> Routes {
    let mut ctx = context();
    ctx.tool_registry = registry.map(|r| Rc::new(r) as Rc<dyn DashboardToolRegistry>);
    Routes::new(handle_mcp_routes, ctx)
}

fn assert_sanitized(raw: &str) {
    assert!(!raw.contains("sourcePath"), "{raw}");
    assert!(!raw.contains("activeEditorInstanceId"), "{raw}");
    assert!(!raw.contains("/Users/"), "{raw}");
}

#[test]
fn status_is_not_installed_without_a_tool_registry() {
    run(async {
        let answer = routes(None).get("/api/mcp/status").await;
        assert!(answer.handled);
        assert_eq!(answer.status, 200);
        assert_eq!(answer.json(), json!({"installed": false, "status": null}));
    });
}

#[test]
fn status_is_sanitized() {
    run(async {
        let registry = Registry {
            status: Some(sample_status()),
            ..Registry::default()
        };
        let answer = routes(Some(registry)).get("/api/mcp/status").await;
        assert!(answer.handled);
        assert_eq!(answer.status, 200);
        let body = answer.json();
        assert_eq!(body["installed"], true);
        let status = &body["status"];
        assert_eq!(status["bridgeState"], "connected");
        assert_eq!(status["bridgeConnected"], true);
        assert_eq!(status["toolCount"], 14);
        assert_eq!(status["availableToolCount"], 12);
        assert_eq!(status["activeEditorProjectName"], "MyGame");
        assert_sanitized(&answer.text);
    });
}

#[test]
fn status_is_not_installed_when_the_registry_has_none() {
    run(async {
        let answer = routes(Some(Registry::default()))
            .get("/api/mcp/status")
            .await;
        assert!(answer.handled);
        assert_eq!(answer.json(), json!({"installed": false, "status": null}));
    });
}

#[test]
fn reconnects_and_answers_the_sanitized_status() {
    run(async {
        let calls = Rc::new(RefCell::default());
        let registry = Registry {
            status: Some(sample_status()),
            reconnects: Some(Rc::clone(&calls)),
        };
        let answer = routes(Some(registry))
            .send("POST", "/api/mcp/reconnect", &[], "")
            .await;
        assert!(answer.handled);
        // Once, and asked for by a person.
        assert_eq!(*calls.borrow(), [Some(true)]);
        let body = answer.json();
        assert_eq!(body["success"], true);
        assert_eq!(body["bridgeConnected"], true);
        assert_eq!(body["status"]["bridgeState"], "connected");
        assert_sanitized(&answer.text);
    });
}

#[test]
fn reconnect_is_503_without_a_capable_registry() {
    run(async {
        let answer = routes(None)
            .send("POST", "/api/mcp/reconnect", &[], "")
            .await;
        assert!(answer.handled);
        assert_eq!(answer.status, 503);
    });
}

#[test]
fn get_reconnect_is_405() {
    run(async {
        let calls = Rc::new(RefCell::default());
        let registry = Registry {
            status: Some(sample_status()),
            reconnects: Some(Rc::clone(&calls)),
        };
        let answer = routes(Some(registry)).get("/api/mcp/reconnect").await;
        assert!(answer.handled);
        assert_eq!(answer.status, 405);
        assert!(calls.borrow().is_empty());
    });
}

#[test]
fn an_unknown_mcp_url_is_not_handled() {
    run(async {
        let answer = routes(None).get("/api/mcp/foo").await;
        assert!(!answer.handled);
        assert_eq!(answer.text, "");
    });
}
