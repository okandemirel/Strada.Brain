//! One role's assignment: the pin, the router's pick, or the current worker.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionTraceSource, RoutingDecision, TaskClassification,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::supervisor::supervisor_types::{
    CatalogSnapshotVersion, create_catalog_version,
};
use sb_js::{to_lower_case, trim};
use sb_providers::agents::providers::provider_identity::canonicalize_provider_name;
use sb_providers::agents::providers::selection::model_selector::ActiveInfo;

use super::types::{
    RoutedProvider, RoutingRequest, SupervisorAssignment, SupervisorRole, SupervisorRoutingContext,
};

/// `canonicalizeProviderName(name) ?? name.trim().toLowerCase()`.
pub(crate) fn canonical_or_lower(name: &str) -> String {
    canonicalize_provider_name(Some(name)).unwrap_or_else(|| to_lower_case(trim(name)))
}

/// `canonicalizeProviderName(name) ?? name`.
pub(crate) fn canonical_or_same(name: &str) -> String {
    canonicalize_provider_name(Some(name)).unwrap_or_else(|| name.to_owned())
}

/// `canonicalizeProviderName(info.providerName) ?? info.providerName` of a hard pin, as
/// `buildCatalogAssignmentMetadata` first reads it: a pin without a name throws there.
pub(crate) fn pinned_provider_name(active: &ActiveInfo) -> Result<String, AppError> {
    active
        .provider_name
        .as_deref()
        .map(canonical_or_same)
        .ok_or_else(|| {
            let mut error = AppError::new("Cannot read properties of undefined (reading 'trim')");
            error.name = "TypeError".to_owned();
            error
        })
}

/// Records a selection the router did not score, so the routing history names the provider
/// that actually runs.
pub(crate) fn record_unscored_selection(
    ctx: &SupervisorRoutingContext,
    task: TaskClassification,
    identity_key: &str,
    provider: &str,
    reason: &str,
) -> Result<(), AppError> {
    let Some(router) = &ctx.provider_router else {
        return Ok(());
    };
    router.record_decision(RoutingDecision {
        provider: provider.to_owned(),
        model: None,
        reason: reason.to_owned(),
        task,
        timestamp: sb_rt::date_now(),
        identity_key: Some(identity_key.to_owned()),
        shared: None,
        catalog_signal: None,
        replay_signal: None,
    })
}

#[derive(Clone, Debug, Default)]
pub struct CatalogAssignmentMetadata {
    pub assignment_version: Option<f64>,
    pub catalog_version: Option<String>,
}

pub fn build_static_supervisor_assignment(
    role: SupervisorRole,
    provider_name: &str,
    model_id: Option<&str>,
    provider: Rc<dyn IAIProvider>,
    reason: &str,
    trace_source: Option<ExecutionTraceSource>,
    metadata: Option<CatalogAssignmentMetadata>,
) -> SupervisorAssignment {
    let metadata = metadata.unwrap_or_default();
    SupervisorAssignment {
        role,
        provider_name: provider_name.to_owned(),
        model_id: model_id.map(str::to_owned),
        provider,
        reason: reason.to_owned(),
        trace_source,
        assignment_version: metadata.assignment_version,
        catalog_version: metadata.catalog_version,
        served_by: None,
        substitution: None,
    }
}

pub fn build_catalog_assignment_metadata(
    ctx: &SupervisorRoutingContext,
    provider_name: &str,
    model_id: Option<&str>,
    identity_key: &str,
    assignment_version: Option<f64>,
) -> Result<CatalogAssignmentMetadata, AppError> {
    let canonical = canonical_or_lower(provider_name);
    let routing = ctx
        .provider_manager
        .get_routing_metadata(&canonical, model_id, identity_key)?;
    let Some(routing) = routing else {
        return Ok(CatalogAssignmentMetadata {
            assignment_version,
            catalog_version: Some(create_catalog_version(&CatalogSnapshotVersion {
                provider: &canonical,
                model: model_id,
                updated_at: None,
                stale: false,
                degraded: false,
            })),
        });
    };
    Ok(CatalogAssignmentMetadata {
        assignment_version: assignment_version.or(Some(routing.assignment_version)),
        catalog_version: Some(create_catalog_version(&CatalogSnapshotVersion {
            provider: &routing.provider,
            model: Some(&routing.model),
            updated_at: routing.catalog.updated_at,
            stale: routing.catalog.stale,
            degraded: routing.catalog.degraded,
        })),
    })
}

pub struct NamedProvider {
    pub provider_name: String,
    pub provider: Rc<dyn IAIProvider>,
    pub used_fallback: bool,
}

pub fn get_provider_by_name_or_fallback(
    ctx: &SupervisorRoutingContext,
    provider_name: Option<&str>,
    fallback_provider_name: &str,
    fallback_provider: &Rc<dyn IAIProvider>,
    model_id: Option<&str>,
) -> Result<NamedProvider, AppError> {
    let normalized = provider_name.map(canonical_or_lower);
    let normalized_fallback = canonicalize_provider_name(Some(fallback_provider_name))
        .or_else(|| canonicalize_provider_name(Some(&fallback_provider.name())))
        .unwrap_or_else(|| to_lower_case(trim(fallback_provider_name)));
    let built = match normalized.as_deref().filter(|n| !n.is_empty()) {
        Some(name) => ctx.provider_manager.get_provider_by_name(name, model_id)?,
        None => None,
    };
    // When the named provider cannot be built, the fallback runs, and the assignment carries
    // the fallback's name.
    Ok(match (built, normalized) {
        (Some(provider), Some(provider_name)) => NamedProvider {
            provider_name,
            provider,
            used_fallback: false,
        },
        _ => NamedProvider {
            provider_name: normalized_fallback,
            provider: Rc::clone(fallback_provider),
            used_fallback: true,
        },
    })
}

/// The seat an assignment names when the provider came from `getProvider`, whose own name is
/// no seat.
pub fn active_seat_name(
    ctx: &SupervisorRoutingContext,
    identity_key: &str,
    provider: &Rc<dyn IAIProvider>,
) -> Result<String, AppError> {
    let active = ctx
        .provider_manager
        .get_active_info(identity_key)?
        .and_then(|info| info.provider_name);
    Ok(match active {
        Some(active) => canonical_or_same(&active),
        None => provider.name(),
    })
}

pub fn resolve_provider_model_id(
    ctx: &SupervisorRoutingContext,
    provider_name: &str,
    identity_key: &str,
) -> Result<Option<String>, AppError> {
    let normalized = canonical_or_lower(provider_name);
    let active = ctx.provider_manager.get_active_info(identity_key)?;
    if let Some(active) = active {
        let name = active.provider_name.as_deref().map(canonical_or_same);
        if name.as_deref() == Some(normalized.as_str())
            && let Some(model) = active.model.filter(|m| !m.is_empty())
        {
            return Ok(Some(model));
        }
    }

    let execution = ctx
        .provider_manager
        .list_execution_candidates(identity_key)?
        .into_iter()
        .find(|c| canonical_or_same(&c.name) == normalized)
        .and_then(|c| c.default_model)
        .filter(|m| !m.is_empty());
    if execution.is_some() {
        return Ok(execution);
    }

    Ok(ctx
        .provider_manager
        .list_available()?
        .into_iter()
        .find(|c| canonical_or_same(&c.name) == normalized)
        .and_then(|c| c.default_model))
}

#[allow(clippy::too_many_arguments)]
fn assigned(
    ctx: &SupervisorRoutingContext,
    role: SupervisorRole,
    provider_name: &str,
    model_id: Option<&str>,
    provider: Rc<dyn IAIProvider>,
    reason: &str,
    identity_key: &str,
) -> Result<SupervisorAssignment, AppError> {
    let metadata =
        build_catalog_assignment_metadata(ctx, provider_name, model_id, identity_key, None)?;
    Ok(build_static_supervisor_assignment(
        role,
        provider_name,
        model_id,
        provider,
        reason,
        None,
        Some(metadata),
    ))
}

pub struct SupervisorAssignmentRequest<'a> {
    pub role: SupervisorRole,
    pub task: TaskClassification,
    pub phase: Option<&'a str>,
    pub identity_key: &'a str,
    pub fallback_name: &'a str,
    pub fallback_provider: &'a Rc<dyn IAIProvider>,
    pub task_description: Option<&'a str>,
    pub project_world_fingerprint: Option<&'a str>,
}

pub fn resolve_supervisor_assignment(
    ctx: &SupervisorRoutingContext,
    request: &SupervisorAssignmentRequest<'_>,
) -> Result<SupervisorAssignment, AppError> {
    let &SupervisorAssignmentRequest {
        role,
        task,
        identity_key,
        fallback_name,
        fallback_provider,
        ..
    } = request;
    let active = ctx.provider_manager.get_active_info(identity_key)?;
    let canonical_fallback = canonical_or_lower(fallback_name);
    if let Some(active) = &active
        && active.selection_mode.as_deref() == Some("strada-hard-pin")
    {
        // `getProvider` throws when the pinned provider can no longer be built; that degrades
        // to the fallback worker.
        let pinned = || -> Result<SupervisorAssignment, AppError> {
            let provider = ctx.provider_manager.get_provider(identity_key)?;
            let pinned_name = pinned_provider_name(active)?;
            let metadata = build_catalog_assignment_metadata(
                ctx,
                &pinned_name,
                active.model.as_deref(),
                identity_key,
                None,
            )?;
            let pinned = build_static_supervisor_assignment(
                role,
                &pinned_name,
                active.model.as_deref(),
                provider,
                &format!("honored the explicit user hard pin for {role}"),
                Some(ExecutionTraceSource::SupervisorStrategy),
                Some(metadata),
            );
            record_unscored_selection(
                ctx,
                task,
                identity_key,
                &pinned.provider_name,
                &pinned.reason,
            )?;
            Ok(pinned)
        };
        return match pinned() {
            Ok(pinned) => Ok(pinned),
            Err(_) => {
                let model = resolve_provider_model_id(ctx, fallback_name, identity_key)?;
                let reason = "hard-pinned provider unavailable, reusing the current worker";
                record_unscored_selection(ctx, task, identity_key, &canonical_fallback, reason)?;
                assigned(
                    ctx,
                    role,
                    &canonical_fallback,
                    model.as_deref(),
                    Rc::clone(fallback_provider),
                    reason,
                    identity_key,
                )
            }
        };
    }

    if ctx.provider_router.is_none() {
        let model = resolve_provider_model_id(ctx, fallback_name, identity_key)?;
        return assigned(
            ctx,
            role,
            fallback_name,
            model.as_deref(),
            Rc::clone(fallback_provider),
            "routing unavailable, reusing the current worker",
            identity_key,
        );
    }

    // Routing failure is not fatal: the fallback provider takes over.
    if let Ok(routed) = routed_assignment(ctx, request, &canonical_fallback) {
        return Ok(routed);
    }

    let model = resolve_provider_model_id(ctx, fallback_name, identity_key)?;
    let reason = "routing fallback, reusing the current worker";
    record_unscored_selection(ctx, task, identity_key, &canonical_fallback, reason)?;
    assigned(
        ctx,
        role,
        &canonical_fallback,
        model.as_deref(),
        Rc::clone(fallback_provider),
        reason,
        identity_key,
    )
}

fn routed_assignment(
    ctx: &SupervisorRoutingContext,
    request: &SupervisorAssignmentRequest<'_>,
    canonical_fallback: &str,
) -> Result<SupervisorAssignment, AppError> {
    let Some(router) = &ctx.provider_router else {
        return Err(AppError::new("no router"));
    };
    let identity_key = request.identity_key;
    let routing = RoutingRequest {
        identity_key,
        task_description: request.task_description,
        project_world_fingerprint: request.project_world_fingerprint,
    };
    let routed: RoutedProvider =
        match router.resolve_with_catalog(request.task, request.phase, routing) {
            Some(routed) => routed?,
            None => router.resolve(request.task, request.phase, routing)?,
        };
    let resolved = get_provider_by_name_or_fallback(
        ctx,
        Some(&routed.provider),
        canonical_fallback,
        request.fallback_provider,
        routed.model.as_deref(),
    )?;
    // The routed model belongs to the routed provider; a fallback runs its own.
    let model = match routed.model.filter(|_| !resolved.used_fallback) {
        Some(model) => Some(model),
        None => resolve_provider_model_id(ctx, &resolved.provider_name, identity_key)?,
    };
    let reason = if resolved.used_fallback && !routed.provider.is_empty() {
        format!(
            "{}; routed provider '{}' is unavailable, reusing the current worker",
            routed.reason, routed.provider
        )
    } else {
        routed.reason
    };
    // The router recorded its pick; when that pick cannot run, record the worker that will.
    if resolved.used_fallback {
        record_unscored_selection(
            ctx,
            request.task,
            identity_key,
            &resolved.provider_name,
            &reason,
        )?;
    }
    let metadata = build_catalog_assignment_metadata(
        ctx,
        &resolved.provider_name,
        model.as_deref(),
        identity_key,
        routed.assignment_version,
    )?;
    Ok(build_static_supervisor_assignment(
        request.role,
        &resolved.provider_name,
        model.as_deref(),
        resolved.provider,
        &reason,
        None,
        Some(metadata),
    ))
}
