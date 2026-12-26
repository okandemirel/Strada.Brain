//! `agents/providers/selection/task-aware-provider.ts`: the provider a worker turn is sent to.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::TaskClassification;
use sb_contracts::agents::providers::provider_interface::IAIProvider;

use super::model_chooser::{ModelPick, SeatModel};
use super::model_selector::{Substitution, failed_in_conversation};

type Provider = Result<Option<Rc<dyn IAIProvider>>, AppError>;

/// What a worker turn asks of its provider manager. `None` from a method: the manager has none.
pub trait TaskAwareSeats {
    fn get_provider_by_name(&self, _name: &str, _model: Option<&str>) -> Option<Provider> {
        None
    }
    fn get_primary_provider_by_name(&self, _name: &str, _model: Option<&str>) -> Option<Provider> {
        None
    }
    fn build_resilient_provider_with_order(
        &self,
        _order: &[String],
        _primary_model: Option<&str>,
    ) -> Option<Provider> {
        None
    }
    fn build_picked_provider(
        &self,
        _pick: &ModelPick,
        _baseline: &SeatModel,
        _order: Option<&[String]>,
    ) -> Option<Provider> {
        None
    }
}

pub trait TaskAwareRouter {
    fn resolve_ranked(
        &self,
        task: &TaskClassification,
        phase: Option<&str>,
        identity_key: Option<&str>,
    ) -> Result<Vec<String>, AppError>;
}

#[derive(Clone, Default)]
pub struct TaskAwareOptions {
    pub model_id: Option<String>,
    pub identity_key: Option<String>,
    pub pinned: Option<bool>,
    /// The assignment's model was substituted: it is sent with what it stands in for behind it.
    pub substitution: Option<Substitution>,
}

pub fn task_aware_provider(
    seats: &dyn TaskAwareSeats,
    router: Option<&dyn TaskAwareRouter>,
    primary_name: &str,
    task: Option<&TaskClassification>,
    phase: Option<&str>,
    options: Option<&TaskAwareOptions>,
) -> Provider {
    let model_id = options.and_then(|o| o.model_id.as_deref());
    let pinned = options.and_then(|o| o.pinned) == Some(true);
    let identity_key = options
        .and_then(|o| o.identity_key.as_deref())
        .filter(|k| !k.is_empty());
    // An assigned run is pinned to its pick, and still falls back to what it stood in for.
    let substitution = options
        .and_then(|o| o.substitution.as_ref())
        .filter(|s| !pinned || s.assigned);
    if let Some(substitution) = substitution
        && substitution.pick.seat == primary_name
        && Some(substitution.pick.model.as_str()) == model_id
    {
        let (pick, baseline) = (&substitution.pick, &substitution.baseline);
        let rest = if substitution.assigned {
            Some(Vec::new())
        } else {
            ranked_seats(router, task, phase, identity_key)
        };
        // It failed this conversation: the turn goes to what it stood in for, as a chain still,
        // so the reply says which model did the work.
        let runs = if failed_in_conversation(&pick.seat, &pick.model) {
            ModelPick {
                seat: baseline.seat.clone(),
                model: baseline.model.clone(),
                ..ModelPick::default()
            }
        } else {
            pick.clone()
        };
        return seats
            .build_picked_provider(&runs, baseline, rest.as_deref())
            .unwrap_or(Ok(None));
    }
    let by_name = || {
        seats
            .get_provider_by_name(primary_name, model_id)
            .unwrap_or(Ok(None))
    };

    // A pinned strategy is materialized exactly: the bare provider and model, never a chain.
    if pinned {
        return seats
            .get_primary_provider_by_name(primary_name, model_id)
            .unwrap_or(Ok(None));
    }
    // No router or no task classification: the resilient single-name materialization.
    let (Some(router), Some(task)) = (router, task) else {
        return by_name();
    };

    let ranked = || -> Provider {
        let ranked_order = router.resolve_ranked(task, phase, identity_key)?;
        if ranked_order.len() <= 1 {
            return by_name();
        }
        // Primary first, then the router's order.
        let mut order = vec![primary_name.to_owned()];
        for name in ranked_order {
            if !order.contains(&name) {
                order.push(name);
            }
        }
        if let Some(built) = seats.build_resilient_provider_with_order(&order, model_id)
            && let Some(provider) = built?
        {
            return Ok(Some(provider));
        }
        by_name()
    };
    // Any error on the way falls back to the selected provider and model.
    ranked().or_else(|_| by_name())
}

fn ranked_seats(
    router: Option<&dyn TaskAwareRouter>,
    task: Option<&TaskClassification>,
    phase: Option<&str>,
    identity_key: Option<&str>,
) -> Option<Vec<String>> {
    let ranked = router?.resolve_ranked(task?, phase, identity_key).ok()?;
    (!ranked.is_empty()).then_some(ranked)
}
