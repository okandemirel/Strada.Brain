//! `dashboard/server-mcp-routes.ts`: the Unity MCP bridge's status and reconnect.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::{Object, Value};
use sb_nodehost::core::strada_mcp_tool_loader::StradaMcpRuntimeStatus;
use sb_rt::detach;

use super::server_types::{
    DashboardToolRegistry, RouteContext, object, send_json, send_json_error,
};
use crate::channels::web::transport::http::Exchange;

/// The status as it may leave the process: without `sourcePath`, an absolute path, and
/// `activeEditorInstanceId`, an internal identifier.
fn sanitized(status: StradaMcpRuntimeStatus) -> Value {
    let count = |n: usize| Value::Number(n as f64);
    let or_null = |text: Option<String>| text.map_or(Value::Null, Value::from);
    let mut out = Object::new();
    out.insert("installed", Value::Bool(status.installed));
    out.insert("version", status.version);
    out.insert("toolCount", count(status.tool_count));
    out.insert("resourceCount", count(status.resource_count));
    out.insert("promptCount", count(status.prompt_count));
    out.insert("bridgeConfigured", Value::Bool(status.bridge_configured));
    out.insert("bridgeConnected", Value::Bool(status.bridge_connected));
    out.insert("bridgeState", status.bridge_state);
    out.insert("availableToolCount", count(status.available_tool_count));
    out.insert("unavailableToolCount", count(status.unavailable_tool_count));
    out.insert(
        "activeEditorPort",
        status.active_editor_port.map_or(Value::Null, Value::from),
    );
    out.insert(
        "activeEditorProjectName",
        or_null(status.active_editor_project_name),
    );
    out.insert(
        "editorSelectionSource",
        or_null(status.editor_selection_source),
    );
    out.insert("editorDiscoveryCount", status.editor_discovery_count);
    if let Some(reason) = status.bridge_unavailable_reason {
        out.insert("bridgeUnavailableReason", reason);
    }
    if let Some(error) = status.last_error {
        out.insert("lastError", error);
    }
    if let Some(version) = status.bridge_protocol_version {
        out.insert("bridgeProtocolVersion", version);
    }
    out.insert(
        "bridgeCapabilityMethodCount",
        count(status.bridge_capability_method_count),
    );
    out.insert(
        "installSource",
        status.install_source.map_or(Value::Null, Value::from),
    );
    out.insert(
        "refusedCopy",
        status.refused_copy.map_or(Value::Null, |(path, reason)| {
            object([("path", path.into()), ("reason", reason.into())])
        }),
    );
    Value::Object(out)
}

fn status_of(
    registry: &dyn DashboardToolRegistry,
) -> Result<Option<StradaMcpRuntimeStatus>, AppError> {
    Ok(registry
        .get_strada_mcp_runtime_status()
        .transpose()?
        .flatten())
}

fn is(url: &str, path: &str) -> bool {
    url == path
        || url
            .strip_prefix(path)
            .is_some_and(|rest| rest.starts_with('?'))
}

/// Tries to handle a Unity MCP bridge route. True when it was handled.
pub fn handle_mcp_routes(
    url: &str,
    method: &str,
    ex: &Exchange,
    ctx: &Rc<RouteContext>,
) -> Result<bool, AppError> {
    let res = &ex.res;
    if is(url, "/api/mcp/status") {
        let status = match &ctx.tool_registry {
            Some(registry) => status_of(registry.as_ref())?,
            None => None,
        };
        let (installed, status) = status.map_or((false, Value::Null), |status| {
            (status.installed, sanitized(status))
        });
        let body = object([("installed", Value::Bool(installed)), ("status", status)]);
        send_json(res, &body, 200);
        return Ok(true);
    }

    if is(url, "/api/mcp/reconnect") {
        if method != "POST" {
            send_json_error(res, 405, "Method not allowed");
            return Ok(true);
        }
        let registry = ctx.tool_registry.clone();
        let Some((registry, pending)) = registry.and_then(|registry| {
            let pending = registry.try_strada_mcp_reconnect(Some(true))?;
            Some((registry, pending))
        }) else {
            send_json_error(res, 503, "MCP runtime not available");
            return Ok(true);
        };
        let pending = sb_rt::start(pending);
        let res = res.clone();
        detach("mcp reconnect", async move {
            let answer = match pending.await {
                Ok(connected) => status_of(registry.as_ref()).map(|status| (connected, status)),
                Err(error) => Err(error),
            };
            match answer {
                Ok((connected, status)) => {
                    let body = object([
                        ("success", Value::Bool(true)),
                        ("bridgeConnected", Value::Bool(connected)),
                        ("status", status.map_or(Value::Null, sanitized)),
                    ]);
                    send_json(&res, &body, 200);
                }
                Err(error) => send_json_error(&res, 500, &error.message),
            }
            Ok(())
        });
        return Ok(true);
    }

    Ok(false)
}
