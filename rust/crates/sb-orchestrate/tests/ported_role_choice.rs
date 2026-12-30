//! `agents/providers/selection/role-choice.test.ts`: the real node verifier and the real consensus
//! and clarification reviewer resolvers, with a chooser that records what it was asked. The
//! acceptance writer's cases are in `sb-acceptance`. Model ids are invented.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionRole, ExecutionTrace, ExecutionTraceSource, TaskClassification,
    TaskComplexity, TaskCriticality, TaskType,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::supervisor::supervisor_types::WorkerExecutionEnvelope;
use sb_contracts::supervisor::supervisor_types::{NodeResult, NodeStatus, SupervisorContext};
use sb_goals::supervisor::supervisor_types::VerificationVerdict;
use sb_orchestrate::supervisor::node_scope::supervisor_node_run_id;
use sb_orchestrate::supervisor::supervisor_verification::{
    Candidate, VerifierProviders, create_supervisor_node_verifier,
};
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::selection::model_chooser::{
    ChoiceRequest, ChoiceRole, ModelChooser, ModelPick, SeatModel, Standing,
};
use sb_providers::agents::providers::selection::model_roster::ModelRosterStore;
use sb_providers::agents::providers::selection::model_selector::{
    ActiveInfo, AvailableProvider, ModelSelector, PickedProviders, install_model_selector,
};
use sb_providers::agents::providers::selection::model_verdicts::{
    ModelVerdicts, install_model_verdicts, note_model_trace,
};
use sb_testkit::tests::helpers::usage_ledger_harness::{ScriptedReply, scripted_provider};
use sb_turn::agents::orchestrator_supervisor_routing::{
    RoutingProviders, SupervisorAssignment, SupervisorExecutionStrategy, SupervisorRoutingContext,
    TaskClassifying, build_static_supervisor_assignment, resolve_consensus_review_assignment,
};
use sb_turn::agents::providers::selection::clarification_review_assignment::clarification_review_assignment;

fn provider(name: &str) -> Rc<dyn IAIProvider> {
    Rc::new(scripted_provider(
        name,
        vec![ScriptedReply::Reply {
            text: r#"{"verdict":"approve"}"#.into(),
            usage: None,
        }],
        false,
    ))
}

fn seat_model(seat: &str, model: &str) -> SeatModel {
    SeatModel {
        seat: seat.to_owned(),
        model: model.to_owned(),
    }
}

/// The chooser's answer: the first of `offers` the asking place allows.
#[derive(Default)]
struct Chooser {
    offers: RefCell<Vec<SeatModel>>,
    asked: RefCell<Vec<ChoiceRequest>>,
}

impl ModelChooser for Chooser {
    fn choose(&self, request: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        self.asked.borrow_mut().push(request.clone());
        Ok(self
            .offers
            .borrow()
            .iter()
            .find(|&offer| request.allows.as_ref().is_none_or(|allows| allows(offer)))
            .map(|offer| ModelPick {
                seat: offer.seat.clone(),
                model: offer.model.clone(),
                newcomer: true,
                account_listed_model: true,
                why: "test".to_owned(),
                ..ModelPick::default()
            }))
    }
    fn trial(&self, _: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        Err(AppError::new("a role asked for a trial"))
    }
    fn standing(
        &self,
        _: WorkloadType,
        _: ChoiceRole,
        _: &SeatModel,
    ) -> Result<Standing, AppError> {
        Ok(Standing {
            label: "unproven".to_owned(),
            n: 0.0,
            price: None,
        })
    }
    fn stands(&self, _: Option<&ModelPick>, _: &SeatModel) -> Result<bool, AppError> {
        Ok(true)
    }
}

type Built = (SeatModel, SeatModel, Option<Vec<String>>);

/// Two seats: alpha did the work, beta is today's reviewer.
#[derive(Default)]
struct Manager {
    built: RefCell<Vec<Built>>,
}

impl PickedProviders for Manager {
    fn get_active_info(&self, _: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(Some(ActiveInfo {
            provider_name: Some("alpha".to_owned()),
            model: Some("a-1".to_owned()),
            selection_mode: None,
        }))
    }
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(seats())
    }
    fn can_build_picked(&self) -> bool {
        true
    }
    fn build_picked_provider(
        &self,
        pick: &ModelPick,
        baseline: &SeatModel,
        order: Option<&[String]>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        self.built.borrow_mut().push((
            seat_model(&pick.seat, &pick.model),
            baseline.clone(),
            order.map(<[String]>::to_vec),
        ));
        Ok(Some(provider(&format!("picked-{}", pick.seat))))
    }
}

impl VerifierProviders for Manager {
    fn list_execution_candidates(
        &self,
        _: Option<&str>,
    ) -> Option<Result<Vec<Candidate>, AppError>> {
        Some(Ok(vec![
            ("alpha".to_owned(), Some("a-1".to_owned())),
            ("beta".to_owned(), Some("b-1".to_owned())),
        ]))
    }
    fn get_provider_by_name(
        &self,
        name: &str,
        _: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(Some(provider(name)))
    }
    fn get_primary_provider_by_name(
        &self,
        name: &str,
        _: Option<&str>,
    ) -> Option<Result<Option<Rc<dyn IAIProvider>>, AppError>> {
        Some(Ok(Some(provider(name))))
    }
    fn allows_provider(&self, _: &str) -> Option<bool> {
        None
    }
}

fn context() -> SupervisorContext {
    SupervisorContext {
        envelope: WorkerExecutionEnvelope {
            chat_id: "chat-1".to_owned(),
            channel_type: None,
            conversation_id: None,
            user_id: None,
            task_run_id: Some("task-1".to_owned()),
            assigned_provider: None,
            assigned_model: None,
            attachments: None,
            user_content: None,
            on_usage: None,
            workspace_lease: None,
            workspace_policy: None,
            node_workspaces: None,
            monitor_scope: None,
        },
        signal: None,
        planning_prompt: None,
        goal_tree: None,
        on_goal_decomposed: None,
        on_planning_usage: None,
        report_update: None,
        on_liveness: None,
        run_budget: None,
        node_budget: None,
    }
}

fn node(seat: &str) -> NodeResult {
    NodeResult {
        node_id: "n1".to_owned(),
        status: NodeStatus::Ok,
        output: "done".into(),
        blocked_reason: None,
        artifacts: Vec::new(),
        tool_results: Vec::new(),
        provider: seat.to_owned(),
        model: "a-1".to_owned(),
        cost: 0.0,
        duration: 0.0,
        terminal_key: None,
        infrastructure_fault: None,
    }
}

struct World {
    chooser: Rc<Chooser>,
    manager: Rc<Manager>,
}

impl World {
    async fn verify(&self, seat: &str) -> VerificationVerdict {
        let health =
            ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
        create_supervisor_node_verifier(self.manager.clone(), health, Some(false))(
            node(seat),
            context(),
        )
        .await
        .unwrap()
    }
}

fn world<F: Future<Output = ()> + 'static>(body: impl FnOnce(World) -> F + 'static) {
    sb_rt::run(async move {
        let dir = sb_replay::TempDir::new().unwrap();
        sb_log::create_logger("error", &dir.join("test.log")).unwrap();
        let chooser = Rc::new(Chooser::default());
        let uninstall = install_model_selector(Rc::new(ModelSelector::new(
            chooser.clone(),
            Box::new(|_| Ok(())),
            Rc::new(sb_rt::date_now),
        )));
        body(World {
            chooser,
            manager: Rc::default(),
        })
        .await;
        uninstall();
    })
    .unwrap();
}

#[test]
fn keeps_todays_reviewer_when_nothing_is_measured_better() {
    world(|w| async move {
        assert_eq!(w.verify("alpha").await.verifier_provider, "beta");
        let asked = w.chooser.asked.borrow();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].kind, WorkloadType::Review);
        assert_eq!(asked[0].role, ChoiceRole::Unmeasured);
        assert_eq!(asked[0].baseline, seat_model("beta", "b-1"));
        assert!(w.manager.built.borrow().is_empty());
    });
}

#[test]
fn takes_a_chosen_model_with_only_todays_reviewer_behind_it_never_on_the_workers_seat() {
    world(|w| async move {
        *w.chooser.offers.borrow_mut() =
            vec![seat_model("alpha", "a-9"), seat_model("gamma", "g-1")];
        assert_eq!(w.verify("alpha").await.verifier_provider, "gamma");
        assert_eq!(
            *w.manager.built.borrow(),
            vec![(
                seat_model("gamma", "g-1"),
                seat_model("beta", "b-1"),
                Some(Vec::new())
            )]
        );
    });
}

#[test]
fn judges_independence_by_the_seat_that_served_the_work_not_the_one_the_node_names() {
    world(|w| async move {
        let roster =
            Rc::new(ModelRosterStore::new(sb_sqlite::Db::spawn().unwrap(), ":memory:").unwrap());
        let remove = install_model_verdicts(Rc::new(ModelVerdicts::new(
            roster.clone(),
            Box::new(|_| true),
            Rc::new(sb_rt::date_now),
        )));
        note_model_trace(&ExecutionTrace {
            provider: "beta".to_owned(),
            model: Some("b-1".to_owned()),
            model_unconfirmed: None,
            role: ExecutionRole::Executor,
            phase: ExecutionPhase::Executing,
            source: ExecutionTraceSource::SupervisorStrategy,
            reason: String::new(),
            task: TaskClassification {
                r#type: TaskType::Analysis,
                complexity: TaskComplexity::Moderate,
                criticality: TaskCriticality::Medium,
            },
            timestamp: 0.0,
            identity_key: None,
            chat_id: None,
            task_run_id: Some(supervisor_node_run_id(Some("task-1"), "chat-1", "n1")),
        });
        *w.chooser.offers.borrow_mut() = vec![seat_model("beta", "b-9")];
        // Assigned to gamma, served by beta: beta may neither review nor be chosen to.
        assert_eq!(w.verify("gamma").await.verifier_provider, "alpha");
        assert!(w.manager.built.borrow().is_empty());
        remove();
        roster.close();
    });
}

/// `listAvailable` of the original's manager: every list it has is these two seats.
fn seats() -> Vec<AvailableProvider> {
    [("alpha", "a-1"), ("beta", "b-1")]
        .map(|(name, model)| AvailableProvider {
            name: name.to_owned(),
            default_model: Some(model.to_owned()),
        })
        .to_vec()
}

impl RoutingProviders for Manager {
    fn get_provider(&self, _: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Ok(provider("alpha"))
    }
    fn get_provider_by_name(
        &self,
        name: &str,
        _: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(Some(provider(name)))
    }
    fn get_primary_provider_by_name(
        &self,
        name: &str,
        _: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(Some(provider(name)))
    }
    fn list_execution_candidates(&self, _: &str) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(seats())
    }
    fn list_routable(&self) -> Result<Option<Vec<AvailableProvider>>, AppError> {
        Ok(Some(seats()))
    }
}

fn analysis() -> TaskClassification {
    TaskClassification {
        r#type: TaskType::Analysis,
        complexity: TaskComplexity::Moderate,
        criticality: TaskCriticality::Medium,
    }
}

struct Classifies;

impl TaskClassifying for Classifies {
    fn classify(&self, _: &str) -> TaskClassification {
        analysis()
    }
}

fn assignment(role: ExecutionRole, seat: &str, model: &str) -> SupervisorAssignment {
    build_static_supervisor_assignment(role, seat, Some(model), provider(seat), "today", None, None)
}

fn worker() -> SupervisorAssignment {
    assignment(ExecutionRole::Executor, "alpha", "a-1")
}

fn reviewer() -> SupervisorAssignment {
    assignment(ExecutionRole::Reviewer, "beta", "b-1")
}

impl World {
    fn routing(&self) -> SupervisorRoutingContext {
        SupervisorRoutingContext {
            provider_manager: self.manager.clone(),
            provider_router: None,
            model_intelligence: None,
            metrics: None,
            rate_limiter: None,
            task_classifier: Rc::new(Classifies),
            health: ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
        }
    }

    fn consensus(&self) -> SupervisorAssignment {
        resolve_consensus_review_assignment(&self.routing(), &reviewer(), &worker(), "chat-1")
            .unwrap()
            .unwrap()
    }

    fn clarification(&self) -> SupervisorAssignment {
        let strategy = SupervisorExecutionStrategy {
            task: analysis(),
            planner: worker(),
            executor: worker(),
            reviewer: reviewer(),
            synthesizer: worker(),
            uses_multiple_providers: true,
            provider_pinned: false,
        };
        clarification_review_assignment(&self.routing(), "chat-1", Some(&strategy)).unwrap()
    }
}

fn named(assignment: &SupervisorAssignment) -> (&str, Option<&str>) {
    (
        assignment.provider_name.as_str(),
        assignment.model_id.as_deref(),
    )
}

#[test]
fn stay_as_routed_when_nothing_is_measured_better() {
    world(|w| async move {
        assert_eq!(named(&w.consensus()), ("beta", Some("b-1")));
        assert_eq!(named(&w.clarification()), ("beta", Some("b-1")));
        let roles: Vec<ChoiceRole> = w.chooser.asked.borrow().iter().map(|r| r.role).collect();
        assert_eq!(roles, [ChoiceRole::Unmeasured, ChoiceRole::Unmeasured]);
        assert!(w.manager.built.borrow().is_empty());
    });
}

#[test]
fn a_consensus_replacement_is_never_on_the_workers_seat() {
    world(|w| async move {
        *w.chooser.offers.borrow_mut() =
            vec![seat_model("alpha", "a-9"), seat_model("gamma", "g-1")];
        assert_eq!(named(&w.consensus()), ("gamma", Some("g-1")));
        let built = w.manager.built.borrow();
        assert_eq!(built.len(), 1);
        assert_eq!(built[0].1, seat_model("beta", "b-1"));
        assert_eq!(built[0].2, Some(Vec::new()));
    });
}

#[test]
fn a_clarification_replacement_is_never_the_workers_model() {
    world(|w| async move {
        *w.chooser.offers.borrow_mut() =
            vec![seat_model("alpha", "a-1"), seat_model("gamma", "g-1")];
        assert_eq!(named(&w.clarification()), ("gamma", Some("g-1")));
    });
}
