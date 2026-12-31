//! The calls to the running runtime, and what is said when there is no answer to use.

use sb_instance::core::daemon_dashboard_client::{
    DaemonDashboardClient, DaemonOperatorClient, DashboardClientResolution, DashboardReadResult,
    OperatorClientResolution,
};
use sb_js::json::{Object, Value};
use sb_js::zod::Schema;

use super::DaemonCliDeps;
use super::wire;
use crate::command_io::{Io, Thrown};

/// The local operator client, or `None` after saying why there is none (COR-13).
pub(super) async fn operator_client_for(
    what: &str,
    deps: &DaemonCliDeps,
    io: &mut Io<'_, '_>,
) -> Option<DaemonOperatorClient> {
    // `await getOperatorClient?.()`: a tick is taken with no operator connection too.
    let resolution = match &deps.operator {
        Some(operator) => operator().await,
        None => {
            sb_rt::yield_now().await;
            OperatorClientResolution::Unavailable {
                message: "no operator connection is configured for this CLI".to_owned(),
            }
        }
    };
    match resolution {
        OperatorClientResolution::Unavailable { message } => {
            io.fail(&format!("Cannot {what}: {message}."));
            None
        }
        OperatorClientResolution::Ok { client } => Some(client),
    }
}

/// A read that failed: what went wrong, as the client says it.
fn failure(result: &DashboardReadResult) -> String {
    match result {
        DashboardReadResult::Ok { .. } => String::new(),
        DashboardReadResult::Unreachable { message } => message.clone(),
        DashboardReadResult::Refused { message, .. } => message.to_string_lossy(),
    }
}

fn object_of(body: &Value) -> Object {
    body.as_object().cloned().unwrap_or_default()
}

/// POSTs a state change as the local operator. On any failure it says what could not be done and
/// why, sets the exit code and returns `None`.
///
/// With `answers_refusals`, the schema also describes the runtime's refusals, which the caller
/// prints itself.
pub async fn post_to_dashboard(
    what: &str,
    path: &str,
    body: Value,
    schema: Schema,
    answers_refusals: bool,
    deps: &DaemonCliDeps,
    io: &mut Io<'_, '_>,
) -> Result<Option<Value>, Thrown> {
    let Some(client) = operator_client_for(what, deps, io).await else {
        return Ok(None);
    };
    let posted = client
        .post_json(path, &object_of(&body), None)
        .map_err(|e| e.message)?;
    let result = posted.await;
    if let DashboardReadResult::Refused {
        body: Some(body), ..
    } = &result
        && answers_refusals
        && let Ok(answer) = schema.safe_parse(body.clone())
    {
        return Ok(Some(answer));
    }
    let DashboardReadResult::Ok { body } = result else {
        io.fail(&format!("Cannot {what}: {}", failure(&result)));
        return Ok(None);
    };
    let Ok(parsed) = schema.safe_parse(body) else {
        io.fail(&format!(
            "Cannot {what}: the dashboard at {} answered POST {path} in an unexpected shape.",
            client.base_url
        ));
        return Ok(None);
    };
    Ok(Some(parsed))
}

/// GETs `path` for a read-only command. The answer comes with the base URL it was read from.
pub async fn read_from_dashboard(
    what: &str,
    path: &str,
    schema: Schema,
    deps: &DaemonCliDeps,
    io: &mut Io<'_, '_>,
) -> Option<(Value, String)> {
    let resolution = deps.dashboard.as_ref().map_or_else(
        || DashboardClientResolution::Unavailable {
            message: "no dashboard connection is configured for this CLI".to_owned(),
        },
        |dashboard| dashboard(),
    );
    let client: DaemonDashboardClient = match resolution {
        DashboardClientResolution::Unavailable { message } => {
            io.fail(&format!("Cannot read {what}: {message}."));
            return None;
        }
        DashboardClientResolution::Ok { client } => client,
    };
    let result = client.get_json(path).await;
    let DashboardReadResult::Ok { body } = result else {
        io.fail(&format!("Cannot read {what}: {}", failure(&result)));
        return None;
    };
    let Ok(parsed) = schema.safe_parse(body) else {
        io.fail(&format!(
            "Cannot read {what}: the dashboard at {} answered {path} in an unexpected shape.",
            client.base_url
        ));
        return None;
    };
    Some((parsed, client.base_url))
}

/// `/api/agents`, or `None` after saying why there are none.
pub async fn read_agents(deps: &DaemonCliDeps, io: &mut Io<'_, '_>) -> Option<Vec<Value>> {
    let (data, _) = read_from_dashboard(
        "the agent sessions",
        "/api/agents",
        wire::agents(),
        deps,
        io,
    )
    .await?;
    if !wire::is_true(&data, "enabled") {
        io.fail("Multi-agent mode is not enabled in the running Strada.");
        return None;
    }
    Some(wire::list(&data, "agents").to_vec())
}

pub async fn read_delegations(deps: &DaemonCliDeps, io: &mut Io<'_, '_>) -> Option<Value> {
    let (data, _) = read_from_dashboard(
        "the delegations",
        "/api/delegations",
        wire::delegations(),
        deps,
        io,
    )
    .await?;
    if !wire::is_true(&data, "enabled") {
        io.log("Task delegation is not enabled in the running Strada");
        return None;
    }
    Some(data)
}

pub async fn read_deployment(deps: &DaemonCliDeps, io: &mut Io<'_, '_>) -> Option<Value> {
    let (data, _) = read_from_dashboard(
        "the deployment status",
        "/api/deployment",
        wire::deployment(),
        deps,
        io,
    )
    .await?;
    if !wire::is_true(&data, "enabled") {
        io.log(
            "Deployment is not active in the running Strada (DEPLOY_ENABLED=false, or daemon mode is off)",
        );
        return None;
    }
    Some(data)
}
