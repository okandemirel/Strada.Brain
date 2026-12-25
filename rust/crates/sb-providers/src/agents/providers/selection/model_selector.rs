//! `agents/providers/selection/model-selector.ts`: the one helper every place that chooses a
//! model goes through.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    RoutingDecision, TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::json::Value;
use sb_log::{Meta, get_logger_safe};

use super::conversation_hold::{
    ConversationHolds, conversation_key, seat_model_key, selection_run,
};
use super::model_chooser::{
    Allows, ChoiceRequest, ChoiceRole, ModelChooser, ModelPick, SeatModel, Tier,
};
use super::trial_policy::TrialCounter;
use crate::agents::providers::ordered::Map;
use crate::agents::providers::provider_behavioral_profiles::WorkloadType;
use crate::agents::providers::provider_registry::ChainMember;

/// What `getActiveInfo` says of a conversation.
#[derive(Clone, Debug, Default)]
pub struct ActiveInfo {
    pub provider_name: Option<String>,
    pub model: Option<String>,
    pub selection_mode: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct AvailableProvider {
    pub name: String,
    pub default_model: Option<String>,
}

/// What a place asks of its provider manager; one that cannot build a pick is left alone.
pub trait PickedProviders {
    /// `Some(false)`: this manager runs the models it was built with.
    fn chooses_models(&self) -> Option<bool> {
        None
    }
    fn get_active_info(&self, _identity_key: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(None)
    }
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(Vec::new())
    }
    /// Whether it has `buildPickedProvider`.
    fn can_build_picked(&self) -> bool {
        false
    }
    fn build_picked_provider(
        &self,
        _pick: &ModelPick,
        _baseline: &SeatModel,
        _order: Option<&[String]>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(None)
    }
}

#[derive(Clone)]
pub struct SubstitutionRequest {
    pub kind: WorkloadType,
    pub role: Option<ChoiceRole>,
    /// What today's code would run; no model means the seat's configured one.
    pub seat: String,
    pub model: Option<String>,
    pub identity_key: Option<String>,
    /// `Some(false)` for a call of its own, which no conversation keeps.
    pub held: Option<bool>,
    pub task: Option<TaskClassification>,
    pub allows: Option<Allows>,
    pub tier: Option<Tier>,
    pub vision: Option<bool>,
    /// Low-risk work: every fifth such pick of a kind is a trial.
    pub trial: Option<bool>,
    /// Chosen for a run that has not started.
    pub own_run: Option<bool>,
}

impl SubstitutionRequest {
    pub fn new(kind: WorkloadType, seat: impl Into<String>) -> Self {
        Self {
            kind,
            role: None,
            seat: seat.into(),
            model: None,
            identity_key: None,
            held: None,
            task: None,
            allows: None,
            tier: None,
            vision: None,
            trial: None,
            own_run: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Substitution {
    pub pick: ModelPick,
    pub baseline: SeatModel,
    /// Chosen when the run was assigned: it runs the pick and then the baseline.
    pub assigned: bool,
}

/// Assigned runs remembered until they start.
const ASSIGNED_RUNS: usize = 1000;

#[derive(Default)]
struct Runs {
    runs: Map<String, Substitution>,
    /// The models that failed an assigned run: it is a conversation of its own.
    failures: std::collections::HashMap<String, HashSet<String>>,
}

pub struct ModelSelector {
    holds: ConversationHolds<ModelPick>,
    trials: TrialCounter,
    runs: RefCell<Runs>,
    chooser: Rc<dyn ModelChooser>,
    record: Box<dyn Fn(RoutingDecision) -> Result<(), AppError>>,
    now: Rc<dyn Fn() -> f64>,
}

/// For the routing view, where the asking place classified no task.
fn task_type_of(kind: WorkloadType) -> TaskType {
    match kind {
        WorkloadType::Planning => TaskType::Planning,
        WorkloadType::Implementation => TaskType::CodeGeneration,
        WorkloadType::Review => TaskType::CodeReview,
        WorkloadType::Analysis => TaskType::Analysis,
        WorkloadType::Coordination => TaskType::SimpleQuestion,
        WorkloadType::Debugging => TaskType::Debugging,
    }
}

impl ModelSelector {
    pub fn new(
        chooser: Rc<dyn ModelChooser>,
        record: Box<dyn Fn(RoutingDecision) -> Result<(), AppError>>,
        now: Rc<dyn Fn() -> f64>,
    ) -> Self {
        let held_now = now.clone();
        Self {
            holds: ConversationHolds::new(Box::new(move || held_now())),
            trials: TrialCounter::default(),
            runs: RefCell::default(),
            chooser,
            record,
            now,
        }
    }

    pub fn assign(&self, run: &str, substitution: Substitution) {
        let mut state = self.runs.borrow_mut();
        state.runs.delete(run);
        state.failures.remove(run);
        state.runs.set(
            run.to_owned(),
            Substitution {
                assigned: true,
                ..substitution
            },
        );
        if state.runs.len() <= ASSIGNED_RUNS {
            return;
        }
        if let Some(oldest) = state.runs.first_key() {
            state.runs.delete(&oldest);
            state.failures.remove(&oldest);
        }
    }

    pub fn assignment(&self, run: &str) -> Option<Substitution> {
        self.runs.borrow().runs.get(run).cloned()
    }

    pub fn substitute(
        &self,
        providers: &dyn PickedProviders,
        request: &SubstitutionRequest,
    ) -> Result<Option<Substitution>, AppError> {
        if !providers.can_build_picked() {
            return Ok(None);
        }
        if request.own_run != Some(true)
            && (providers.chooses_models() == Some(false)
                || selection_run().and_then(|r| r.delegated) == Some(true))
        {
            return Ok(None);
        }
        let active = match &request.identity_key {
            Some(key) => providers.get_active_info(key)?,
            None => None,
        };
        if active.as_ref().and_then(|a| a.selection_mode.as_deref()) == Some("strada-hard-pin") {
            return Ok(None);
        }
        let model = match &request.model {
            Some(model) => Some(model.clone()),
            None => providers
                .list_available()?
                .into_iter()
                .find(|entry| entry.name == request.seat)
                .and_then(|entry| entry.default_model),
        };
        let Some(model) = model else {
            return Ok(None);
        };

        let baseline = SeatModel {
            seat: request.seat.clone(),
            model,
        };
        let role = request.role.unwrap_or_default();
        let key = if request.held == Some(false) {
            None
        } else {
            conversation_key()
        };
        let mut decided = false;
        let mut decide = |failed: Option<HashSet<String>>| -> Result<Option<ModelPick>, AppError> {
            decided = true;
            let choice = ChoiceRequest {
                kind: request.kind,
                role,
                baseline: baseline.clone(),
                failed,
                allows: request.allows.clone(),
                tier: request.tier,
                vision: request.vision,
            };
            let due = request.trial == Some(true)
                && role == ChoiceRole::Worker
                && self.trials.due(request.kind);
            if due && let Some(pick) = self.chooser.trial(&choice)? {
                return Ok(Some(pick));
            }
            self.chooser.choose(&choice)
        };
        let signature = active.as_ref().map_or_else(String::new, |a| {
            let text = |v: &Option<String>| v.clone().unwrap_or_else(|| "undefined".to_owned());
            format!(
                "{}:{}:{}",
                a.selection_mode.clone().unwrap_or_default(),
                text(&a.provider_name),
                text(&a.model)
            )
        });
        let pick = match &key {
            None => decide(None)?,
            Some(key) => self.holds.choose(
                key,
                &signature,
                &seat_model_key(&baseline.seat, &baseline.model),
                |failed| decide(Some(failed.clone())),
                |held| self.chooser.stands(held, &baseline),
            )?,
        };
        if decided {
            self.explain(request, &baseline, pick.as_ref(), key.is_some())?;
        }
        Ok(pick.map(|pick| Substitution {
            pick,
            baseline,
            assigned: false,
        }))
    }

    /// A model failed the running conversation.
    pub fn member_failed(&self, seat: &str, model: &str) {
        if let Some(run) = self.assigned_run() {
            // A node's or sub-agent's failure is its run's, not the chat's that started it.
            let mut state = self.runs.borrow_mut();
            let failed = state.failures.entry(run).or_default();
            failed.insert(seat_model_key(seat, model));
            return;
        }
        if let Some(key) = conversation_key() {
            self.holds.failed(&key, seat, model);
        }
    }

    pub fn failed_here(&self, seat: &str, model: &str) -> bool {
        if let Some(run) = self.assigned_run() {
            let state = self.runs.borrow();
            return state
                .failures
                .get(&run)
                .is_some_and(|failed| failed.contains(&seat_model_key(seat, model)));
        }
        conversation_key().is_some_and(|key| self.holds.failed_here(&key, seat, model))
    }

    fn assigned_run(&self) -> Option<String> {
        let run = selection_run()?.task_run_id?;
        self.runs.borrow().runs.get(&run).is_some().then_some(run)
    }

    fn explain(
        &self,
        request: &SubstitutionRequest,
        baseline: &SeatModel,
        pick: Option<&ModelPick>,
        held: bool,
    ) -> Result<(), AppError> {
        let runs = pick.map_or_else(
            || baseline.clone(),
            |p| SeatModel {
                seat: p.seat.clone(),
                model: p.model.clone(),
            },
        );
        let baseline_name = format!("{}:{}", baseline.seat, baseline.model);
        let standing =
            self.chooser
                .standing(request.kind, request.role.unwrap_or_default(), &runs)?;
        let why = pick.map_or(
            "nothing is measured better, so today's choice stands",
            |p| p.why.as_str(),
        );
        let mut line = Meta::new();
        line.insert("kind", request.kind.as_str());
        line.insert("seat", runs.seat.as_str());
        line.insert("model", runs.model.as_str());
        line.insert("baseline", baseline_name.as_str());
        line.insert("substituted", pick.is_some());
        line.insert("label", standing.label);
        line.insert("n", standing.n);
        match standing.price {
            Some(price) => line.insert("price", price),
            None => line.insert("price", Value::from("unknown")),
        }
        line.insert("held", held);
        line.insert("why", why);
        get_logger_safe()
            .info("Model pick", Some(line))
            .map_err(|e| AppError::new(e.message))?;
        let Some(pick) = pick else { return Ok(()) };
        let identity_key = request.identity_key.clone().filter(|k| !k.is_empty());
        (self.record)(RoutingDecision {
            provider: pick.seat.clone(),
            model: Some(pick.model.clone()),
            // The model is in the reason too: the chat's routing view prints no model column.
            reason: format!(
                "model selection: {}:{} instead of {baseline_name}, {}",
                pick.seat, pick.model, pick.why
            ),
            task: request.task.unwrap_or(TaskClassification {
                r#type: task_type_of(request.kind),
                complexity: TaskComplexity::Moderate,
                criticality: TaskCriticality::Medium,
            }),
            timestamp: (self.now)(),
            shared: identity_key.is_none().then_some(true),
            identity_key,
            catalog_signal: None,
            replay_signal: None,
        })
    }
}

thread_local! {
    static ACTIVE: RefCell<Option<Rc<ModelSelector>>> = const { RefCell::new(None) };
}

fn active() -> Option<Rc<ModelSelector>> {
    ACTIVE.with_borrow(Clone::clone)
}

/// The returned function removes the selector unless another has replaced it.
pub fn install_model_selector(selector: Rc<ModelSelector>) -> Box<dyn Fn()> {
    ACTIVE.set(Some(selector.clone()));
    Box::new(move || {
        let mine = ACTIVE.with_borrow(|have| {
            have.as_ref()
                .is_some_and(|have| Rc::ptr_eq(have, &selector))
        });
        if mine {
            ACTIVE.set(None);
        }
    })
}

/// A run never fails because a model could not be chosen: today's choice stands.
pub fn substitute_model(
    providers: &dyn PickedProviders,
    request: &SubstitutionRequest,
) -> Option<Substitution> {
    let selector = active()?;
    match selector.substitute(providers, request) {
        Ok(substitution) => substitution,
        Err(error) => {
            let mut meta = Meta::new();
            meta.insert("error", error.message);
            let _ = get_logger_safe().warn("Model selection failed", Some(meta));
            None
        }
    }
}

/// A substitution and the provider that runs it.
pub type Picked = (Substitution, Rc<dyn IAIProvider>);

/// The substitution and the provider that runs it; `None` when today's choice stands.
pub fn picked_provider(
    providers: &dyn PickedProviders,
    request: &SubstitutionRequest,
    order: Option<&[String]>,
) -> Result<Option<Picked>, AppError> {
    let Some(substitution) = substitute_model(providers, request) else {
        return Ok(None);
    };
    let provider =
        providers.build_picked_provider(&substitution.pick, &substitution.baseline, order)?;
    Ok(provider.map(|provider| (substitution, provider)))
}

/// A chosen model first, then what today's code would have run, then today's other seats.
pub fn picked_members(
    pick: &ModelPick,
    baseline: &SeatModel,
    seats: &[String],
) -> Vec<ChainMember> {
    let mut members = vec![ChainMember {
        seat: pick.seat.clone(),
        model: Some(pick.model.clone()),
        newcomer: Some(pick.newcomer),
        account_listed_model: Some(pick.account_listed_model),
    }];
    if seat_model_key(&pick.seat, &pick.model) != seat_model_key(&baseline.seat, &baseline.model) {
        members.push(ChainMember {
            seat: baseline.seat.clone(),
            model: Some(baseline.model.clone()),
            ..ChainMember::default()
        });
    }
    for other in seats {
        if *other != baseline.seat {
            members.push(ChainMember {
                seat: other.clone(),
                ..ChainMember::default()
            });
        }
    }
    members
}

pub fn selector_installed() -> bool {
    active().is_some()
}

pub fn assign_run(run: &str, substitution: Substitution) {
    if let Some(selector) = active() {
        selector.assign(run, substitution);
    }
}

pub fn assignment_of(run: &str) -> Option<Substitution> {
    active().and_then(|selector| selector.assignment(run))
}

pub fn note_member_failed(seat: &str, model: &str) {
    if let Some(selector) = active() {
        selector.member_failed(seat, model);
    }
}

pub fn failed_in_conversation(seat: &str, model: &str) -> bool {
    active().is_some_and(|selector| selector.failed_here(seat, model))
}
