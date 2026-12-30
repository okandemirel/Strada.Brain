//! `agent-core/agent-core.ts`: observe, score, reason with the model, act. Run as part of the
//! heartbeat's tick.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

use sb_budget::agents::providers::billed_call::{
    OwnerlessBilling, ProviderCallBilling, billed_chat,
};
use sb_contracts::agent_core::routing::routing_types::TaskClassification;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::tasks::types::{DAEMON_RUN_CHANNEL, TaskStatus};
use sb_contracts::traits::{AgentCoreLoop, TaskControl, TaskControlSubmitOptions};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::jsre::RegExp;
use sb_js::number::round;
use sb_kernel::agent_core::routing::provider_router::{ProviderRouter, ResolveOptions};
use sb_kernel::agent_core::routing::task_classifier::TaskClassifier;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_outage::all_providers_cooling_down_ms;
use sb_providers::agents::providers::selection::model_selector::{
    PickedProviders, SubstitutionRequest, picked_provider,
};
use sb_providers::agents::providers::selection::model_verdicts::task_type_to_workload;
use sb_records::learning::learning_metrics::LearningMetrics;
use sb_rt::{date_now, start, yield_now};

use super::agent_core_types::{
    ActionDecision, ActionType, AgentCoreConfig, BudgetTrackerRef, DEFAULT_AGENT_CORE_CONFIG,
    InstinctRetrieverRef, PartialAgentCoreConfig,
};
use super::log;
use super::observation_engine::ObservationEngine;
use super::observation_types::{
    AgentObservation, ObservationOptions, ObservationSource, create_observation,
};
use super::priority_scorer::PriorityScorer;
use super::reasoning_prompt::{
    ReasoningPromptParams, build_reasoning_prompt, parse_reasoning_response,
};

/// The reasoning belongs to no run; the tasks it submits are the daemon's, so its calls are
/// booked there too.
const BILLING_PURPOSE: &str = "agent-core-reasoning";

const SYSTEM_PROMPT: &str =
    "You are an autonomous agent that observes the environment and decides what to do.";

const FOREGROUND_DECISION_DEFER_MINUTES: f64 = 5.0;
/// An unacted batch is deferred past the engine's dedup window.
const UNACTED_BATCH_RECHECK_MINUTES: f64 = 1.0;
/// Unreadable reasoning rounds an observation absorbs before it is left alone.
const MAX_UNPARSED_ROUNDS: u32 = 3;
const UNPARSED_COOLDOWN_MINUTES: f64 = 60.0;
/// Below the score of a failed task outcome.
const LLM_PRIORITY_THRESHOLD_CEILING: f64 = 80.0;
const PRIORITY_THRESHOLD_OVERRIDE_TTL_MS: f64 = 30.0 * 60_000.0;
const BELOW_THRESHOLD_RECHECK_MINUTES: f64 = 5.0;
/// Messages decided before anyone has written to the daemon: the newest few are kept.
const MAX_HELD_FOR_OPERATOR: usize = 10;

/// The dynamic `import()` of the learning metrics.
const IMPORT_TICKS: usize = 7;

/// The provider manager's part: what `pickedProvider` asks, and `getProviderByName`.
pub trait MaterializingManager: PickedProviders {
    fn get_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError>;
}

impl MaterializingManager for sb_providers::agents::providers::provider_manager::ProviderManager {
    fn get_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(
            sb_providers::agents::providers::provider_manager::ProviderManager::get_provider_by_name(
                self, name, model,
            ),
        )
    }
}

/// What `new AgentCore(...)` is given, and the process's provider health registry.
pub struct AgentCoreParts {
    pub observation_engine: Rc<ObservationEngine>,
    pub priority_scorer: PriorityScorer,
    pub provider: Rc<dyn IAIProvider>,
    pub task_manager: Rc<dyn TaskControl>,
    pub channel: Rc<dyn IChannelAdapter>,
    pub budget_tracker: Rc<dyn BudgetTrackerRef>,
    pub instinct_retriever: Option<Rc<dyn InstinctRetrieverRef>>,
    pub config: PartialAgentCoreConfig,
    pub provider_router: Option<Rc<ProviderRouter>>,
    pub provider_manager: Option<Rc<dyn MaterializingManager>>,
    pub health: ProviderHealthRegistry,
}

struct SubmittedTask {
    instinct_ids: Vec<String>,
    created_at: f64,
}

struct SourceBoostOverride {
    source: JsString,
    delta: f64,
    expires_at: f64,
}

/// What the `adjust` action set.
#[derive(Default)]
struct Overrides {
    priority_threshold: Option<(f64, f64)>,
    /// In the order the sources were first boosted.
    source_boosts: Vec<SourceBoostOverride>,
    reasoning_interval_ms: Option<f64>,
}

struct Inner {
    parts: AgentCoreParts,
    config: AgentCoreConfig,
    tick_in_flight: Cell<bool>,
    last_reasoning_ms: Cell<f64>,
    unparsed_rounds: RefCell<HashMap<String, u32>>,
    unparsed_reported: Cell<bool>,
    /// The chat the user last wrote from: where notify and escalate go.
    operator_chat_id: RefCell<Option<String>>,
    held_for_operator: RefCell<VecDeque<JsString>>,
    /// Submitted tasks and the instincts that informed them, in the order of submission.
    submitted: RefCell<Vec<(String, SubmittedTask)>>,
    overrides: RefCell<Overrides>,
}

/// The collected batch, kept for the catch to put back if no action arm consumed it.
#[derive(Default)]
struct Round {
    batch: Vec<AgentObservation>,
    consumed: bool,
}

/// `AgentCore`. Clones are the same loop.
#[derive(Clone)]
pub struct AgentCore(Rc<Inner>);

impl AgentCore {
    /// The daemon's own task identity: no channel claims it.
    pub const AGENT_CHAT_ID: &'static str = "agent-core";
    pub const AGENT_CHANNEL_TYPE: &'static str = DAEMON_RUN_CHANNEL;

    pub fn new(parts: AgentCoreParts) -> Self {
        let given = parts.config;
        let base = DEFAULT_AGENT_CORE_CONFIG;
        let config = AgentCoreConfig {
            min_observation_priority: given
                .min_observation_priority
                .unwrap_or(base.min_observation_priority),
            min_reasoning_interval_ms: given
                .min_reasoning_interval_ms
                .unwrap_or(base.min_reasoning_interval_ms),
            budget_floor_pct: given.budget_floor_pct.unwrap_or(base.budget_floor_pct),
        };
        Self(Rc::new(Inner {
            parts,
            config,
            tick_in_flight: Cell::new(false),
            // Now, so that a restart does not call the model at once.
            last_reasoning_ms: Cell::new(date_now()),
            unparsed_rounds: RefCell::default(),
            unparsed_reported: Cell::new(false),
            operator_chat_id: RefCell::default(),
            held_for_operator: RefCell::default(),
            submitted: RefCell::default(),
            overrides: RefCell::default(),
        }))
    }

    /// Outcome check, observe, orient, decide, act. Never fails.
    pub fn tick(&self) -> impl Future<Output = ()> + 'static {
        let this = self.0.clone();
        async move {
            // No two ticks at once.
            if this.tick_in_flight.replace(true) {
                return;
            }
            let mut round = Round::default();
            if let Err(error) = this.clone().run(&mut round).await {
                log::error(
                    "AgentCore tick error",
                    [("error", Value::from(error.message.as_str()))],
                );
                if !round.consumed && !round.batch.is_empty() {
                    this.requeue_unacted(&round.batch, "tick-error", UNACTED_BATCH_RECHECK_MINUTES);
                }
            }
            this.tick_in_flight.set(false);
        }
    }

    /// A person wrote to the daemon: their chat is where the loop speaks from now on.
    pub fn on_user_activity(&self, chat_id: Option<&str>) {
        if let Some(chat_id) = chat_id.filter(|c| !c.is_empty()) {
            *self.0.operator_chat_id.borrow_mut() = Some(chat_id.to_owned());
        }
        self.0.parts.observation_engine.record_user_activity();
    }

    /// Stops the observation engine.
    pub fn stop(&self) {
        self.0.parts.observation_engine.stop();
    }
}

impl AgentCoreLoop for AgentCore {
    fn tick(&self) -> LocalFuture<'static, Result<(), AppError>> {
        let tick = AgentCore::tick(self);
        Box::pin(async move {
            tick.await;
            Ok(())
        })
    }

    fn on_user_activity(&self, chat_id: Option<&str>) {
        AgentCore::on_user_activity(self, chat_id);
    }
}

fn text(value: &JsString) -> Value {
    Value::String(value.clone())
}

fn cut(value: &JsString, units: i64) -> Value {
    Value::String(value.slice(0, Some(units)))
}

/// `Math.min(100, Math.max(0, n))`, which keeps a NaN.
fn percent(n: f64) -> f64 {
    if n.is_nan() { n } else { n.clamp(0.0, 100.0) }
}

/// The tasks' `workspacePolicy`, of what [`workspace_policy_for`] answered.
fn submit_options(policy: Option<&'static str>) -> TaskControlSubmitOptions {
    TaskControlSubmitOptions {
        origin: Some(TaskOrigin::Daemon),
        trigger_name: None,
        workspace_policy: policy.map(str::to_owned),
        supervisor_mode: None,
        goal_tree: None,
        force_shared_planning: None,
        user_content: None,
        attachments: None,
        orchestrator: None,
        conversation_id: None,
        user_id: None,
        parent_id: None,
        goal_root_id: None,
        agent_id: None,
        campaign_id: None,
    }
}

impl Inner {
    fn chat_known(&self) -> bool {
        self.operator_chat_id.borrow().is_some()
    }

    async fn run(self: Rc<Self>, round: &mut Round) -> Result<(), AppError> {
        // Already decided: delivering it needs no reasoning call, budget or provider.
        if !self.held_for_operator.borrow().is_empty() && self.chat_known() {
            start(self.clone().deliver_held_for_operator()).await;
        }

        // Rate limit, at the runtime override if one is set.
        let interval = self
            .overrides
            .borrow()
            .reasoning_interval_ms
            .unwrap_or(self.config.min_reasoning_interval_ms);
        if date_now() - self.last_reasoning_ms.get() < interval {
            return Ok(());
        }

        // A tick into a full cooldown is a guaranteed error: keep the observations and wait.
        let cooldown_ms = all_providers_cooling_down_ms(&self.parts.health);
        if cooldown_ms > 0.0 {
            log::debug(
                "AgentCore: skipping tick — every provider is cooling down",
                [("waitMs", Value::from(cooldown_ms))],
            );
            return Ok(());
        }

        // `pct` is a 0.0-1.0 fraction.
        let budget = self.parts.budget_tracker.get_usage()?;
        if budget.pct >= 1.0 - self.config.budget_floor_pct / 100.0 {
            log::debug(
                "AgentCore: skipping tick — budget floor reached",
                [("budgetPct", Value::from(budget.pct))],
            );
            return Ok(());
        }

        self.check_completed_tasks()?;

        // 1. Observe.
        let observations = self.parts.observation_engine.collect();
        if observations.is_empty() {
            return Ok(());
        }
        round.batch = observations.clone();

        // 2. Orient.
        let mut ranked = start(self.parts.priority_scorer.score_all(observations.clone())).await;

        // The score before the boost: an observation a negative boost pushed under the
        // threshold was silenced by the override, not by its score.
        self.expire_source_boosts();
        let unboosted: HashMap<String, f64> =
            ranked.iter().map(|o| (o.id.clone(), o.priority)).collect();
        {
            let overrides = self.overrides.borrow();
            for observation in &mut ranked {
                let source = JsString::from(observation.source.as_str());
                let boost = overrides
                    .source_boosts
                    .iter()
                    .find(|b| b.source == source)
                    .map(|b| b.delta)
                    .filter(|delta| *delta != 0.0 && !delta.is_nan());
                if let Some(delta) = boost {
                    observation.priority = percent(observation.priority + delta);
                }
            }
            if !overrides.source_boosts.is_empty() {
                sb_js::sort_by(&mut ranked, |a, b| b.priority - a.priority);
            }
        }

        let threshold = self.effective_priority_threshold();
        let top_priority = ranked.first().map(|o| o.priority);
        if top_priority.is_none_or(|top| top < threshold) {
            log::debug(
                "AgentCore: skipping tick — no high-priority observations",
                [
                    ("count", Value::from(ranked.len() as f64)),
                    ("topPriority", Value::from(top_priority.unwrap_or(0.0))),
                    ("threshold", Value::from(threshold)),
                ],
            );
            // What the raised threshold silenced is kept for a look once it lapses, as it was
            // collected.
            let collected: HashMap<&str, &AgentObservation> =
                observations.iter().map(|o| (o.id.as_str(), o)).collect();
            let silenced: Vec<AgentObservation> = ranked
                .iter()
                .filter(|o| {
                    let before = unboosted.get(&o.id).copied().unwrap_or(o.priority);
                    // `Math.max` keeps a NaN, which passes nothing.
                    !o.priority.is_nan()
                        && !before.is_nan()
                        && o.priority.max(before) >= self.config.min_observation_priority
                })
                .map(|o| (*collected.get(o.id.as_str()).unwrap_or(&o)).clone())
                .collect();
            if !silenced.is_empty() {
                self.requeue_unacted(
                    &silenced,
                    "below-llm-threshold",
                    BELOW_THRESHOLD_RECHECK_MINUTES,
                );
            }
            return Ok(());
        }

        // 3. Decide.
        self.last_reasoning_ms.set(date_now());

        let mut learned_insights: Vec<JsString> = Vec::new();
        let mut matched_instinct_ids: Vec<String> = Vec::new();
        if let Some(retriever) = &self.parts.instinct_retriever {
            let top: Vec<JsString> = ranked.iter().take(3).map(|o| o.summary.clone()).collect();
            // Going on without insights is fine.
            if let Ok(result) =
                start(retriever.get_insights_for_task(sb_js::js_join(&top, "; "))).await
            {
                learned_insights = result.insights;
                matched_instinct_ids = result.matched_instinct_ids;
                if !learned_insights.is_empty() {
                    log::debug(
                        "AgentCore: instinct insights retrieved",
                        [
                            ("count", Value::from(learned_insights.len() as f64)),
                            ("matchedIds", Value::from(matched_instinct_ids.len() as f64)),
                        ],
                    );
                }
            }
        }

        let (active_task_count, active_foreground_task_count) = self.active_counts();

        let history = self.parts.observation_engine.get_history(5);
        let remaining = round_percent(budget.pct);
        let prompt = build_reasoning_prompt(&ReasoningPromptParams {
            observations: &ranked,
            budget_remaining_pct: remaining,
            active_task_count,
            active_foreground_task_count,
            learned_insights: &learned_insights,
            recent_history: &history,
        });

        // Task-aware routing; the default provider where it fails.
        let provider = self
            .routed_provider(&ranked)
            .unwrap_or_else(|| self.parts.provider.clone());

        // The prompt goes as a user message, not as the system prompt.
        let response = billed_chat(
            provider,
            ProviderCallBilling::Ownerless(OwnerlessBilling {
                purpose: BILLING_PURPOSE.to_owned(),
                ownerless: sb_budget::budget::budget_types::BudgetSource::Daemon,
                campaign_id: None,
                served: None,
            }),
            SYSTEM_PROMPT.into(),
            vec![ConversationMessage::User(UserMessage {
                content: UserContent::Text(prompt),
            })],
            Vec::new(),
            None,
        )
        .await?;
        let decision = parse_reasoning_response(Some(&response.text));

        let top_observation = ranked
            .first()
            .map_or(Value::Undefined, |o| cut(&o.summary, 100));
        log::info(
            "AgentCore decision",
            [
                ("action", Value::from(decision.action.as_str())),
                ("reasoning", cut(&decision.reasoning, 200)),
                ("observationCount", Value::from(ranked.len() as f64)),
                ("topObservation", top_observation),
            ],
        );

        // A decision that cannot be carried out is not a decision: charged like an unreadable
        // one.
        if unusable(&decision) {
            let action = decision.action.as_str();
            let exhausted = self.charge_unparsed(&round.batch);
            log::warn(
                "AgentCore decision cannot be carried out",
                [
                    ("action", Value::from(action)),
                    ("reasoning", cut(&decision.reasoning, 200)),
                    ("exhausted", Value::from(exhausted)),
                ],
            );
            self.requeue_unacted(
                &round.batch,
                &format!("unusable-{action}"),
                if exhausted {
                    UNPARSED_COOLDOWN_MINUTES
                } else {
                    UNACTED_BATCH_RECHECK_MINUTES
                },
            );
            round.consumed = true;
            return Ok(());
        }

        // The observations this decision handled.
        let mut handled: HashSet<String> = HashSet::new();
        // A notify or escalate put off for a foreground task postpones the whole batch.
        let mut postponed_for_foreground = false;

        // 4. Act.
        match decision.action {
            ActionType::Execute => {
                if let Some(goal) = truthy(&decision.goal) {
                    self.execute(&decision, goal, &ranked, matched_instinct_ids, &mut handled)?;
                }
            }
            ActionType::Notify => {
                if let Some(message) = truthy(&decision.message) {
                    if self.defer_human_visible_decision(
                        decision.action,
                        ranked.first(),
                        active_foreground_task_count,
                    ) {
                        handled.extend(ranked.first().map(|o| o.id.clone()));
                        postponed_for_foreground = true;
                    } else {
                        start(
                            self.clone()
                                .send_to_operator(message.clone(), "notification"),
                        )
                        .await;
                    }
                }
            }
            ActionType::Escalate => {
                if let Some(question) = truthy(&decision.question) {
                    if self.defer_human_visible_decision(
                        decision.action,
                        ranked.first(),
                        active_foreground_task_count,
                    ) {
                        handled.extend(ranked.first().map(|o| o.id.clone()));
                        postponed_for_foreground = true;
                    } else {
                        let mut asked = JsString::from("[Agent needs input] ");
                        asked.push(question);
                        start(self.clone().send_to_operator(asked, "escalation")).await;
                    }
                }
            }
            ActionType::Batch => {
                if let Some(ids) = decision.batch_observation_ids.as_ref()
                    && !ids.is_empty()
                    && let Some(goal) = truthy(&decision.goal)
                {
                    self.batch(
                        &decision,
                        goal,
                        ids,
                        &ranked,
                        matched_instinct_ids,
                        &mut handled,
                    )?;
                }
            }
            ActionType::Defer => {
                if let Some(top) = ranked.first()
                    && let Some(minutes) = decision.defer_minutes.filter(|m| *m != 0.0)
                {
                    self.parts.observation_engine.defer(top.clone(), minutes);
                    handled.insert(top.id.clone());
                    log::info(
                        "AgentCore: deferred observation",
                        [
                            ("id", Value::from(top.id.as_str())),
                            ("minutes", Value::from(minutes)),
                        ],
                    );
                }
            }
            ActionType::Adjust => self.adjust(&decision),
            ActionType::Wait => {
                // Idle by choice, unless nothing decided it.
                if decision.unparsed {
                    self.clone().unread(&decision, &round.batch);
                    round.consumed = true;
                    return Ok(());
                }
            }
        }

        // A decision that parsed clears the charge.
        {
            let mut rounds = self.unparsed_rounds.borrow_mut();
            for observation in &round.batch {
                rounds.remove(&observation.id);
            }
        }
        // The arms that act on a subset give the rest back.
        if matches!(
            decision.action,
            ActionType::Execute | ActionType::Batch | ActionType::Defer
        ) || postponed_for_foreground
        {
            let unhandled: Vec<AgentObservation> = round
                .batch
                .iter()
                .filter(|o| !handled.contains(&o.id))
                .cloned()
                .collect();
            if !unhandled.is_empty() {
                let (cause, minutes) = if postponed_for_foreground {
                    (
                        "postponed-for-foreground".to_owned(),
                        FOREGROUND_DECISION_DEFER_MINUTES,
                    )
                } else {
                    (
                        format!("unhandled-by-{}", decision.action.as_str()),
                        UNACTED_BATCH_RECHECK_MINUTES,
                    )
                };
                self.requeue_unacted(&unhandled, &cause, minutes);
            }
        }
        round.consumed = true;
        Ok(())
    }

    /// The tasks of the loop's own chat that are running, and the foreground ones.
    fn active_counts(&self) -> (f64, f64) {
        let chat = AgentCore::AGENT_CHAT_ID.to_owned();
        // A manager that fails leaves what was not read yet at zero.
        let Ok(tasks) = self.parts.task_manager.list_tasks(chat.clone()) else {
            return (0.0, 0.0);
        };
        let active = tasks
            .iter()
            .filter(|t| matches!(t.status, TaskStatus::Executing | TaskStatus::Pending))
            .count() as f64;
        (active, self.foreground_count())
    }

    fn foreground_count(&self) -> f64 {
        self.parts
            .task_manager
            .count_active_foreground_tasks(&[AgentCore::AGENT_CHAT_ID.to_owned()])
            .and_then(Result::ok)
            .unwrap_or(0.0)
    }

    /// The provider the router picks for the top observation; `None` for the default one.
    fn routed_provider(&self, ranked: &[AgentObservation]) -> Option<Rc<dyn IAIProvider>> {
        let router = self.parts.provider_router.as_ref()?;
        let manager = self.parts.provider_manager.as_ref()?;
        let top = ranked.first()?;
        let task: TaskClassification = TaskClassifier.classify(&top.summary.to_string_lossy());
        let routed = router
            .resolve(
                task,
                None,
                &ResolveOptions {
                    identity_key: None,
                    task_description: None,
                    project_world_fingerprint: None,
                },
            )
            .ok()?;
        let manager_picks: &dyn MaterializingManager = manager.as_ref();
        let picked = picked_provider(
            manager_picks,
            &SubstitutionRequest {
                model: routed.model.clone(),
                held: Some(false),
                task: Some(task),
                ..SubstitutionRequest::new(
                    task_type_to_workload(task.r#type),
                    routed.provider.clone(),
                )
            },
            None,
        )
        .ok()?;
        match picked {
            Some((_, provider)) => Some(provider),
            None => manager
                .get_provider_by_name(&routed.provider, routed.model.as_deref())
                .ok()?,
        }
    }

    /// Submits a goal and follows its task.
    fn submit(
        &self,
        goal: &JsString,
        policy: Option<&'static str>,
        instinct_ids: Vec<String>,
    ) -> Result<(), AppError> {
        let task = self.parts.task_manager.submit(
            AgentCore::AGENT_CHAT_ID.to_owned(),
            AgentCore::AGENT_CHANNEL_TYPE.to_owned(),
            goal.to_string_lossy(),
            Some(submit_options(policy)),
        )?;
        // Every submitted task is followed up, with instincts or without.
        let entry = SubmittedTask {
            instinct_ids,
            created_at: date_now(),
        };
        let mut submitted = self.submitted.borrow_mut();
        match submitted.iter_mut().find(|(id, _)| *id == task.id) {
            Some((_, held)) => *held = entry,
            None => submitted.push((task.id, entry)),
        }
        Ok(())
    }

    fn execute(
        &self,
        decision: &ActionDecision,
        goal: &JsString,
        ranked: &[AgentObservation],
        instinct_ids: Vec<String>,
        handled: &mut HashSet<String>,
    ) -> Result<(), AppError> {
        let ids = decision
            .batch_observation_ids
            .as_deref()
            .unwrap_or_default();
        if let Some(refusal) = why_not_actionable_work(ranked, ids) {
            self.refuse_goal(decision.action, goal, refusal, ranked);
            return Ok(());
        }
        let policy = workspace_policy_for(ranked.iter().map(|o| o.source), goal);
        self.submit(goal, policy, instinct_ids)?;

        // What the decision named. With no ids, only a single actionable observation is
        // unambiguous.
        let scorer = &self.parts.priority_scorer;
        let answered: Vec<&AgentObservation> = if !ids.is_empty() {
            ranked.iter().filter(|o| named(ids, &o.id)).collect()
        } else {
            let actionable: Vec<_> = ranked.iter().filter(|o| o.actionable).collect();
            if actionable.len() == 1 {
                actionable
            } else {
                Vec::new()
            }
        };
        for observation in answered {
            scorer.record_action(observation);
            handled.insert(observation.id.clone());
        }
        // The top observation is recorded too, so a requeued batch cannot resubmit the goal.
        if let Some(top) = ranked.first().filter(|o| !handled.contains(&o.id)) {
            scorer.record_action(top);
        }
        log::info("AgentCore: submitted goal", [("goal", cut(goal, 200))]);
        Ok(())
    }

    fn batch(
        &self,
        decision: &ActionDecision,
        goal: &JsString,
        ids: &[JsString],
        ranked: &[AgentObservation],
        instinct_ids: Vec<String>,
        handled: &mut HashSet<String>,
    ) -> Result<(), AppError> {
        if let Some(refusal) = why_not_actionable_work(ranked, ids) {
            self.refuse_goal(decision.action, goal, refusal, ranked);
            return Ok(());
        }
        let matched: Vec<&AgentObservation> = ranked.iter().filter(|o| named(ids, &o.id)).collect();
        let context: Vec<JsString> = matched
            .iter()
            .map(|o| {
                let mut entry = JsString::from(format!("[{}] ", o.source.as_str()));
                entry.push(&o.summary);
                entry
            })
            .collect();
        let mut compound = goal.clone();
        compound.push_str(" (context: ");
        compound.push(&sb_js::js_join(&context, "; "));
        compound.push_str(")");
        let policy = workspace_policy_for(matched.iter().map(|o| o.source), &compound);
        self.submit(&compound, policy, instinct_ids)?;
        for observation in &matched {
            self.parts.priority_scorer.record_action(observation);
            handled.insert(observation.id.clone());
        }
        log::info(
            "AgentCore: submitted batch goal",
            [
                ("goal", cut(&compound, 200)),
                ("batchSize", Value::from(matched.len() as f64)),
            ],
        );
        Ok(())
    }

    fn adjust(&self, decision: &ActionDecision) {
        let Some(adjustments) = &decision.adjustments else {
            return;
        };
        if let Some(requested) = adjustments.priority_threshold {
            let applied = requested.min(LLM_PRIORITY_THRESHOLD_CEILING);
            self.overrides.borrow_mut().priority_threshold =
                Some((applied, date_now() + PRIORITY_THRESHOLD_OVERRIDE_TTL_MS));
            if applied != requested {
                log::info(
                    "AgentCore: priorityThreshold override clamped",
                    [
                        ("requested", Value::from(requested)),
                        ("applied", Value::from(applied)),
                        ("ceiling", Value::from(LLM_PRIORITY_THRESHOLD_CEILING)),
                        (
                            "expiresInMinutes",
                            Value::from(PRIORITY_THRESHOLD_OVERRIDE_TTL_MS / 60_000.0),
                        ),
                    ],
                );
            }
        }
        if let Some(boost) = &adjustments.source_boost {
            // It expires like the threshold override.
            let entry = SourceBoostOverride {
                source: boost.source.clone(),
                delta: boost.delta,
                expires_at: date_now() + PRIORITY_THRESHOLD_OVERRIDE_TTL_MS,
            };
            let mut overrides = self.overrides.borrow_mut();
            match overrides
                .source_boosts
                .iter_mut()
                .find(|b| b.source == entry.source)
            {
                Some(held) => *held = entry,
                None => overrides.source_boosts.push(entry),
            }
        }
        if let Some(interval) = adjustments.reasoning_interval_ms {
            self.overrides.borrow_mut().reasoning_interval_ms = Some(interval);
        }
        log::info(
            "AgentCore: adjusted runtime overrides",
            [("adjustments", adjustments.to_value())],
        );
    }

    /// A reply that could not be read: bounded requeueing, then said once.
    fn unread(self: Rc<Self>, decision: &ActionDecision, batch: &[AgentObservation]) {
        let exhausted = self.charge_unparsed(batch);
        log::warn(
            "AgentCore could not read its own reasoning",
            [
                ("reasoning", text(&decision.reasoning)),
                ("observations", Value::from(batch.len() as f64)),
                ("exhausted", Value::from(exhausted)),
            ],
        );
        if !exhausted {
            self.requeue_unacted(batch, "unparsed-decision", UNACTED_BATCH_RECHECK_MINUTES);
            return;
        }
        self.requeue_unacted(
            batch,
            "unparsed-decision-exhausted",
            UNPARSED_COOLDOWN_MINUTES,
        );
        if self.unparsed_reported.replace(true) {
            return;
        }
        let mut warning = JsString::from(format!(
            "I could not read my own reasoning {MAX_UNPARSED_ROUNDS} times in a row ("
        ));
        warning.push(&decision.reasoning);
        warning.push_str(
            "). The observations are held for an hour; the reasoning provider needs a look.",
        );
        // Not awaited; the send never fails.
        start(self.send_to_operator(warning, "unparsed-reasoning warning"));
    }

    /// Says something to the operator; held until a chat is known. Never fails.
    async fn send_to_operator(self: Rc<Self>, message: JsString, what: &'static str) {
        let chat_id = self.operator_chat_id.borrow().clone();
        let Some(chat_id) = chat_id else {
            let held = {
                let mut held = self.held_for_operator.borrow_mut();
                if held.len() >= MAX_HELD_FOR_OPERATOR {
                    held.pop_front();
                }
                held.push_back(message.clone());
                held.len()
            };
            log::warn(
                &format!("AgentCore: {what} held — no one has written to the daemon yet"),
                [
                    ("held", Value::from(held as f64)),
                    ("text", cut(&message, 120)),
                ],
            );
            return;
        };
        let channel = self.parts.channel.clone();
        let chat = chat_id.clone();
        let sent = start(async move { channel.send_text(&chat, &message).await }).await;
        if let Err(error) = sent {
            log::warn(
                &format!("AgentCore: {what} could not be delivered"),
                [
                    ("chatId", Value::from(chat_id.as_str())),
                    ("error", Value::from(error.message.as_str())),
                ],
            );
        }
    }

    async fn deliver_held_for_operator(self: Rc<Self>) {
        if !self.chat_known() {
            return;
        }
        // Not in the middle of the user's own task.
        if self.foreground_count() > 0.0 {
            return;
        }
        let held: Vec<JsString> = self.held_for_operator.borrow_mut().drain(..).collect();
        for message in held {
            start(self.clone().send_to_operator(message, "held message")).await;
        }
    }

    fn expire_source_boosts(&self) {
        let now = date_now();
        self.overrides.borrow_mut().source_boosts.retain(|boost| {
            if now < boost.expires_at {
                return true;
            }
            log::info(
                "AgentCore: sourceBoost override expired",
                [
                    ("source", text(&boost.source)),
                    ("was", Value::from(boost.delta)),
                ],
            );
            false
        });
    }

    /// The adjusted threshold while it lasts, else the configured one.
    fn effective_priority_threshold(&self) -> f64 {
        let held = self.overrides.borrow().priority_threshold;
        let Some((threshold, expires_at)) = held else {
            return self.config.min_observation_priority;
        };
        if date_now() >= expires_at {
            log::info(
                "AgentCore: priorityThreshold override expired",
                [
                    ("was", Value::from(threshold)),
                    ("now", Value::from(self.config.min_observation_priority)),
                ],
            );
            self.overrides.borrow_mut().priority_threshold = None;
            return self.config.min_observation_priority;
        }
        threshold
    }

    /// Charges an unreadable round to every observation; true once one has spent its patience.
    fn charge_unparsed(&self, batch: &[AgentObservation]) -> bool {
        let mut rounds = self.unparsed_rounds.borrow_mut();
        let mut exhausted = false;
        for observation in batch {
            let spent = rounds.entry(observation.id.clone()).or_insert(0);
            *spent += 1;
            if *spent >= MAX_UNPARSED_ROUNDS {
                exhausted = true;
            }
        }
        if rounds.len() > 500 {
            rounds.clear();
        }
        exhausted
    }

    /// Defers the actionable observations of an unacted batch: `inject()` would be suppressed
    /// as a duplicate on the next collect.
    fn requeue_unacted(&self, batch: &[AgentObservation], cause: &str, recheck_minutes: f64) {
        let mut requeued = 0;
        for observation in batch.iter().filter(|o| o.actionable) {
            self.parts
                .observation_engine
                .defer(observation.clone(), recheck_minutes);
            requeued += 1;
        }
        log::info(
            "AgentCore: re-queued unacted observations",
            [
                ("cause", Value::from(cause)),
                ("requeued", Value::from(f64::from(requeued))),
                (
                    "dropped",
                    Value::from((batch.len() - requeued as usize) as f64),
                ),
                ("recheckMinutes", Value::from(recheck_minutes)),
                (
                    "topObservation",
                    batch
                        .first()
                        .map_or(Value::Undefined, |o| cut(&o.summary, 120)),
                ),
            ],
        );
    }

    fn refuse_goal(
        &self,
        action: ActionType,
        goal: &JsString,
        cause: &str,
        ranked: &[AgentObservation],
    ) {
        log::info(
            &format!("AgentCore: refused a goal that {cause}"),
            [
                ("action", Value::from(action.as_str())),
                ("goal", cut(goal, 200)),
                (
                    "topObservation",
                    ranked
                        .first()
                        .map_or(Value::Undefined, |o| cut(&o.summary, 120)),
                ),
            ],
        );
    }

    fn defer_human_visible_decision(
        &self,
        action: ActionType,
        observation: Option<&AgentObservation>,
        active_foreground_task_count: f64,
    ) -> bool {
        if active_foreground_task_count <= 0.0 {
            return false;
        }
        if let Some(observation) = observation {
            self.parts
                .observation_engine
                .defer(observation.clone(), FOREGROUND_DECISION_DEFER_MINUTES);
        }
        log::info(
            "AgentCore: deferred human-visible decision during foreground task",
            [
                ("action", Value::from(action.as_str())),
                (
                    "activeForegroundTaskCount",
                    Value::from(active_foreground_task_count),
                ),
                (
                    "observationSource",
                    observation.map_or(Value::Undefined, |o| Value::from(o.source.as_str())),
                ),
                (
                    "topObservation",
                    observation.map_or(Value::Undefined, |o| cut(&o.summary, 120)),
                ),
                (
                    "deferMinutes",
                    Value::from(if observation.is_some() {
                        FOREGROUND_DECISION_DEFER_MINUTES
                    } else {
                        0.0
                    }),
                ),
            ],
        );
        true
    }

    /// Follows the submitted tasks and injects an observation for each that ended.
    fn check_completed_tasks(&self) -> Result<(), AppError> {
        const TTL_MS: f64 = 7.0 * 24.0 * 60.0 * 60.0 * 1000.0;
        let now = date_now();
        let ids: Vec<String> = self
            .submitted
            .borrow()
            .iter()
            .map(|(id, _)| id.clone())
            .collect();

        for task_id in ids {
            let found = self
                .submitted
                .borrow()
                .iter()
                .find(|(id, _)| *id == task_id)
                .map(|(_, e)| (e.created_at, e.instinct_ids.clone()));
            let Some((created_at, instinct_ids)) = found else {
                continue;
            };
            // Entries that never completed.
            if now - created_at > TTL_MS {
                self.forget(&task_id);
                continue;
            }
            // Not in storage: skipped, no instinct is penalised.
            let Some(task) = self.parts.task_manager.get_status(task_id.clone())? else {
                continue;
            };
            if !matches!(
                task.status,
                TaskStatus::Completed
                    | TaskStatus::Failed
                    | TaskStatus::Blocked
                    | TaskStatus::Cancelled
            ) {
                continue;
            }
            let success = task.status == TaskStatus::Completed;

            let mut summary = JsString::from(format!(
                "Agent task {}: ",
                if success { "succeeded" } else { "failed" }
            ));
            summary.push(&task.title);
            let mut context = Object::new();
            context.insert("taskId", Value::from(task_id.as_str()));
            context.insert("success", Value::from(success));
            self.parts.observation_engine.inject(create_observation(
                ObservationSource::TaskOutcome,
                summary,
                ObservationOptions {
                    priority: Some(if success { 40.0 } else { 70.0 }),
                    context: Some(context),
                    actionable: None,
                },
            ));

            let instinct_count = instinct_ids.len() as f64;
            start(async move {
                for _ in 0..IMPORT_TICKS {
                    yield_now().await;
                }
                LearningMetrics::get_instance().record_outcome(success, instinct_count);
            });

            if let Some(retriever) = &self.parts.instinct_retriever {
                for id in &instinct_ids {
                    if let Some(recorded) = retriever.record_outcome(id, success) {
                        let recorded = start(recorded);
                        start(async move {
                            if let Err(error) = recorded.await {
                                log::debug(
                                    "Instinct outcome recording failed",
                                    [("error", Value::from(error.message.as_str()))],
                                );
                            }
                        });
                    }
                }
            }

            self.forget(&task_id);
        }
        Ok(())
    }

    fn forget(&self, task_id: &str) {
        self.submitted.borrow_mut().retain(|(id, _)| id != task_id);
    }
}

fn round_percent(pct: f64) -> f64 {
    let remaining = round((1.0 - pct) * 100.0);
    if remaining.is_nan() {
        remaining
    } else {
        remaining.max(0.0)
    }
}

/// A text that is there and not empty.
fn truthy(value: &Option<JsString>) -> Option<&JsString> {
    value.as_ref().filter(|v| !v.is_empty())
}

fn named(ids: &[JsString], id: &str) -> bool {
    let id = JsString::from(id);
    ids.contains(&id)
}

fn unusable(decision: &ActionDecision) -> bool {
    match decision.action {
        ActionType::Execute => truthy(&decision.goal).is_none(),
        ActionType::Batch => {
            truthy(&decision.goal).is_none()
                || decision
                    .batch_observation_ids
                    .as_ref()
                    .is_none_or(Vec::is_empty)
        }
        ActionType::Notify => truthy(&decision.message).is_none(),
        ActionType::Defer => decision.defer_minutes.is_none_or(|m| m == 0.0),
        _ => false,
    }
}

/// Why a goal does not answer work in this batch: it answers the observations it names or,
/// naming none, the batch itself. A goal that names nothing beside an informational
/// observation is refused.
fn why_not_actionable_work(
    ranked: &[AgentObservation],
    named_ids: &[JsString],
) -> Option<&'static str> {
    let answered: Vec<&AgentObservation> =
        ranked.iter().filter(|o| named(named_ids, &o.id)).collect();
    if !answered.is_empty() {
        return (!answered.iter().any(|o| o.actionable))
            .then_some("answers only informational observations");
    }
    if !named_ids.is_empty() {
        return Some("names only observations outside this batch");
    }
    if ranked.iter().any(|o| !o.actionable) {
        return Some("names no observation beside an informational one it may answer");
    }
    ranked.is_empty().then_some("has no observation to answer")
}

/// Words that say the goal is about the tree's current state; not the tree words that name a
/// component.
pub const WORKING_TREE_GOAL_RE: &str = r"\b(?:uncommitted|untracked|unstaged|staged changes|working[- ]tree|working copy|git status|git diff|dirty tree|stash(?:ed)?)\b(?!\s+(?:panel|view|screen|page|tab|button|widget|component|dialog|window|menu|bar|indicator|badge|tool|command|script|endpoint|api|module|feature))";
/// Words that say the goal builds something.
const BUILD_SOMETHING_RE: &str = r"\b(?:add|implement|build|create|design|refactor|rename|port|migrate|fix|delete|remove|revert|commit|merge|rebase)\b";
/// The goal saying it will change nothing.
const CHANGES_NOTHING_RE: &str = r"\b(?:do not|don't|without) (?:change|changing|modify|modifying|edit|editing|touch|touching|writ(?:e|ing))\b|\bread[- ]only\b|\bno (?:changes|edits)\b";
/// A verb that only describes.
const DESCRIBES_RE: &str = r"^\s*(?:review|investigate|analy[sz]e|examine|inspect|audit|summari[sz]e|describe|explain|list|report on|look (?:at|into)|check)\b";

fn says(source: &str, goal: &JsString) -> bool {
    let units: Vec<u16> = source.encode_utf16().collect();
    // The patterns are constants of this file and compile.
    RegExp::new(&units, "i").is_ok_and(|mut re| re.test(goal.units()))
}

/// `workspacePolicyFor`: `Some("none")` for a goal about the real working tree, which a
/// worktree lease seeded from HEAD would report as clean.
pub fn workspace_policy_for(
    sources: impl IntoIterator<Item = ObservationSource>,
    goal: &JsString,
) -> Option<&'static str> {
    let saw_git = sources
        .into_iter()
        .any(|source| source == ObservationSource::Git);
    if !saw_git || !says(WORKING_TREE_GOAL_RE, goal) {
        return None;
    }
    if says(CHANGES_NOTHING_RE, goal) || says(DESCRIBES_RE, goal) {
        return Some("none");
    }
    (!says(BUILD_SOMETHING_RE, goal)).then_some("none")
}
