//! `src/agents/orchestrator-supervisor-run-budget.test.ts`: real admission, brain, decomposer,
//! capability matcher and process ledger; the providers, the budget storage and the node
//! executor are seams.
#![allow(clippy::unwrap_used, clippy::float_cmp)]

mod sup1_support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_agent::agents::orchestrator::{
    Orchestrator, SupervisorAdmissionDecision, SupervisorAdmissionRequest,
};
use sb_budget::agents::providers::billed_call::install_provider_usage_ledger;
use sb_budget::budget::budget_config_store::BudgetConfigStorage;
use sb_budget::budget::owner::OwnerRow;
use sb_budget::budget::reservations::ReservationRow;
use sb_budget::budget::unified_budget_manager::{
    BudgetEntry, BudgetEvent, BudgetEventBus, BudgetProcessOptions, BudgetStorage, DailyHistoryRow,
    StorageCapabilities, UnifiedBudgetManager,
};
use sb_contracts::AppError;
use sb_contracts::agent_core::control::budget::Budget;
use sb_contracts::agents::providers::provider_core_interface::{
    MessageContent, TokenUsage, UserContent,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::traits::NodeSupervisor;
use sb_contracts::types::index::ImageSource;
use sb_engine::agent_core::engine::accounting::{
    ProviderUsageLedgerDeps, create_provider_usage_ledger,
};
use sb_js::JsString;
use sb_js::json::Object;
use sb_kernel::agent_core::control::budget_scope::{
    UNSCOPED_DEBIT_LOG, to_budget_usage, with_run_budget_async,
};
use sb_kernel::agent_core::control::create_budget;
use sb_log::logger::get_log_ring_buffer;
use sb_rt::start;
use sup1_support::admission::*;
use sup1_support::*;

const PLAN: &str = r#"{"nodes":[
 {"id":"a","task":"Write the parser for the tide-table file format","dependsOn":[]},
 {"id":"b","task":"Add a test that loads three sample tide tables","dependsOn":["a"]}]}"#;
const TRIAGE: &str = r#"[{"capabilities":["code-gen"],"preference":"quality"},{"capabilities":["code-gen"],"preference":"quality"}]"#;
const SEEN: &str = "- The import screen lists three files\n- One shows a red parse error";

const PLAN_USAGE: (f64, f64) = (200_000.0, 40_000.0);
const GROUNDING_USAGE: (f64, f64) = (3_000.0, 500.0);
const TRIAGE_USAGE: (f64, f64) = (1_200.0, 150.0);
const DAILY_LIMIT_USD: f64 = 10.0;
/// Long enough for the real classifier to call it complex.
const PROMPT: &str = "Import tide tables from three file formats, validate them, and show the import report, which spans the parser, the validation rules and the report view";

fn cost(usage: (f64, f64), provider: &str) -> f64 {
    let usage = TokenUsage {
        input_tokens: usage.0,
        output_tokens: usage.1,
        total_tokens: usage.0 + usage.1,
        ..TokenUsage::default()
    };
    to_budget_usage(Some(&usage), provider, None)
        .cost_usd
        .unwrap_or(0.0)
}

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 5e-10, "{actual} != {expected}");
}

/// A $10 daily limit with nothing spent and nothing reserved.
struct Untouched;

impl BudgetConfigStorage for Untouched {
    fn set_budget_config(&self, _: &str, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn get_all_budget_config(&self) -> Result<Object, AppError> {
        let text = |v: f64| sb_js::json::Value::from(v.to_string().as_str());
        Ok([
            ("dailyLimitUsd", text(DAILY_LIMIT_USD)),
            ("monthlyLimitUsd", text(0.0)),
        ]
        .into_iter()
        .collect())
    }
}

impl BudgetStorage for Untouched {
    fn capabilities(&self) -> StorageCapabilities {
        StorageCapabilities::default()
    }
    fn budget_transaction(
        &self,
        work: &mut dyn FnMut() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        work()
    }
    fn insert_budget_entry(&self, _: BudgetEntry) -> Result<(), AppError> {
        Ok(())
    }
    fn insert_budget_entry_with_source(&self, _: BudgetEntry) -> Result<(), AppError> {
        Ok(())
    }
    fn sum_budget_since(&self, _: f64) -> Result<f64, AppError> {
        Ok(0.0)
    }
    fn sum_budget_by_source(&self, _: f64) -> Result<Object, AppError> {
        Ok(Object::new())
    }
    fn sum_budget_for_source(&self, _: &str, _: f64) -> Result<f64, AppError> {
        Ok(0.0)
    }
    fn sum_budget_since_for_agent(&self, _: f64, _: &str) -> Result<f64, AppError> {
        Ok(0.0)
    }
    fn get_daily_history(&self, _: f64) -> Result<Vec<DailyHistoryRow>, AppError> {
        Ok(Vec::new())
    }
    fn upsert_budget_reservation(&self, _: ReservationRow) -> Result<(), AppError> {
        Ok(())
    }
    fn charge_budget_reservation(&self, _: &str, _: f64, _: f64) -> Result<(), AppError> {
        Ok(())
    }
    fn delete_budget_reservation(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn reconcile_budget_reservation(&self, _: &str, _: f64) -> Result<bool, AppError> {
        Ok(false)
    }
    fn list_budget_reservations(&self) -> Result<Vec<ReservationRow>, AppError> {
        Ok(Vec::new())
    }
    fn touch_budget_owner(&self, _: f64, _: &str, _: f64, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn list_budget_owners(&self) -> Result<Vec<OwnerRow>, AppError> {
        Ok(Vec::new())
    }
    fn prune_budget_owners(&self, _: f64) -> Result<(), AppError> {
        Ok(())
    }
}

struct Quiet;

impl BudgetEventBus for Quiet {
    fn emit(&self, _: BudgetEvent) -> Result<(), AppError> {
        Ok(())
    }
}

/// `vi.spyOn(brain, "shouldExecute").mockReturnValue(false)`.
struct Declines(Rc<dyn NodeSupervisor>);

#[async_trait::async_trait(?Send)]
impl NodeSupervisor for Declines {
    fn should_execute(
        &self,
        _prompt: String,
        _goal_tree: Option<sb_contracts::goals::types::GoalTree>,
    ) -> Result<bool, AppError> {
        Ok(false)
    }

    async fn execute(
        &self,
        task: String,
        context: sb_contracts::supervisor::supervisor_types::SupervisorContext,
    ) -> Result<Option<sb_contracts::supervisor::supervisor_types::SupervisorResult>, AppError>
    {
        self.0.execute(task, context).await
    }
}

#[derive(Clone, Copy, Default)]
struct Options {
    planner_name: Option<&'static str>,
    image: bool,
    brain_declines: bool,
    triage: bool,
}

struct Ran {
    decision: SupervisorAdmissionDecision,
    run_budget: Option<Rc<dyn Budget>>,
    /// What the run budget held, and the slice's cost, as each node was handed out.
    nodes: Vec<(f64, Option<f64>)>,
    vision_calls: usize,
    triage_calls: usize,
}

impl Ran {
    fn budget(&self) -> Rc<dyn Budget> {
        self.run_budget.clone().unwrap()
    }

    fn first_slice(&self) -> f64 {
        self.nodes[0].1.unwrap()
    }
}

/// What the run budget held, and the slice's cost, as each node was handed out.
type HandedOut = Vec<(f64, Option<f64>)>;

/// The budget the executor saw.
type SeenBudget = Rc<RefCell<Option<Rc<dyn Budget>>>>;

async fn run_supervisor(opts: Options) -> Ran {
    // Bootstrap installs the process ledger the direct calls bill through; so does this.
    install_provider_usage_ledger(Some(create_provider_usage_ledger(
        ProviderUsageLedgerDeps::default(),
    )));
    let planner = Fixed::new(
        opts.planner_name.unwrap_or("claude"),
        false,
        PLAN,
        PLAN_USAGE,
    );
    let vision = Fixed::new("claude", true, SEEN, GROUNDING_USAGE);
    let triage = Fixed::new("claude", false, TRIAGE, TRIAGE_USAGE);
    let decomposer = decomposer(planner.clone());
    let matcher = opts.triage.then(|| triage.clone() as Rc<dyn IAIProvider>);
    // One node at a time, so the first node's slice is everything the run budget still holds.
    let brain = brain(decomposer.clone(), 1.0, matcher);
    let nodes: Rc<RefCell<HandedOut>> = Rc::default();
    let seen: SeenBudget = Rc::default();
    let (log, held) = (nodes.clone(), seen.clone());
    brain.set_execute_node(Rc::new(move |node, context, _| {
        held.borrow_mut().clone_from(&context.run_budget);
        log.borrow_mut().push((
            context
                .run_budget
                .as_ref()
                .map_or(f64::NAN, |b| b.remaining_cost_usd()),
            context.node_budget.as_ref().map(|b| b.slice.cost_usd),
        ));
        start(async move { Ok(ok(&node.id)) })
    }));

    let mut options = admission_options(Providers {
        provider: vision.clone(),
        active: "claude",
    });
    let brain: Rc<dyn NodeSupervisor> = Rc::new(brain);
    options.supervisor_brain = Some(if opts.brain_declines {
        Rc::new(Declines(brain))
    } else {
        brain
    });
    options.goal_decomposer = Some(decomposer);
    let orchestrator = Orchestrator::new(options).unwrap();
    orchestrator.set_unified_budget_manager(Rc::new(UnifiedBudgetManager::new(
        Rc::new(Untouched),
        Rc::new(Quiet),
        Some(Rc::new(|_: &str| None)),
        BudgetProcessOptions::default(),
    )));

    // A screenshot of the import screen: rich input, so admission grounds it before planning.
    let with_image = UserContent::Blocks(vec![
        MessageContent::Text {
            text: JsString::from(PROMPT),
        },
        MessageContent::Image {
            source: ImageSource::Base64 {
                media_type: "image/png".to_string(),
                data: "iVBORw0KGgo=".to_string(),
            },
        },
    ]);
    let decision = orchestrator
        .evaluate_supervisor_admission(SupervisorAdmissionRequest {
            prompt: JsString::from(PROMPT),
            chat_id: "chat-1".to_string(),
            channel_type: Some("cli".to_string()),
            user_content: opts.image.then_some(with_image),
            ..SupervisorAdmissionRequest::default()
        })
        .await
        .unwrap();

    if !opts.brain_declines {
        assert_eq!(decision.path(), "supervisor");
        assert_eq!(planner.calls.get(), 1, "the supervisor never planned");
        assert!(!nodes.borrow().is_empty(), "no node was handed out");
    }
    let run_budget = seen.borrow().clone();
    let nodes = nodes.borrow().clone();
    Ran {
        decision,
        run_budget,
        nodes,
        vision_calls: vision.calls.get(),
        triage_calls: triage.calls.get(),
    }
}

/// Every call the admission recorded had a run's Budget in scope.
fn expect_nothing_recorded_unscoped() {
    let unscoped = get_log_ring_buffer()
        .into_iter()
        .filter(|line| line.message.to_string_lossy() == UNSCOPED_DEBIT_LOG)
        .count();
    assert_eq!(
        unscoped, 0,
        "a call was recorded with no run's Budget in scope"
    );
}

#[test]
fn the_plans_tokens_and_cost_leave_the_run_budget_before_the_first_nodes_slice_is_carved() {
    run(async {
        let ran = run_supervisor(Options::default()).await;
        let plan_cost = cost(PLAN_USAGE, "claude");
        assert!(plan_cost > 0.0, "the plan must be priced");
        assert_eq!(ran.budget().spent_output_tokens(), 40_000.0);
        assert_eq!(ran.budget().input_tokens_seen(), 200_000.0);
        close(ran.nodes[0].0, DAILY_LIMIT_USD - plan_cost);
        close(ran.first_slice(), DAILY_LIMIT_USD - plan_cost);
        expect_nothing_recorded_unscoped();
    });
}

#[test]
fn a_plan_on_an_unpriced_provider_counts_its_tokens_and_leaves_the_cost_ceiling_where_it_was() {
    run(async {
        let ran = run_supervisor(Options {
            planner_name: Some("ollama"),
            ..Options::default()
        })
        .await;
        assert_eq!(ran.budget().spent_output_tokens(), 40_000.0);
        close(ran.first_slice(), DAILY_LIMIT_USD);
    });
}

#[test]
fn the_grounding_call_on_an_image_is_debited_from_the_same_run_budget_before_the_nodes_are_carved()
{
    run(async {
        let ran = run_supervisor(Options {
            image: true,
            ..Options::default()
        })
        .await;
        let spent = cost(PLAN_USAGE, "claude") + cost(GROUNDING_USAGE, "claude");
        assert_eq!(ran.vision_calls, 1, "admission never grounded the image");
        assert_eq!(ran.budget().spent_output_tokens(), 40_500.0);
        assert_eq!(ran.budget().input_tokens_seen(), 203_000.0);
        close(ran.first_slice(), DAILY_LIMIT_USD - spent);
        expect_nothing_recorded_unscoped();
    });
}

#[test]
fn the_capability_triage_a_run_bills_through_the_direct_call_ledger_is_debited_before_the_nodes_are_carved()
 {
    run(async {
        let ran = run_supervisor(Options {
            triage: true,
            ..Options::default()
        })
        .await;
        assert!(
            ran.triage_calls >= 1,
            "the matcher never asked its triage model"
        );
        let calls = ran.triage_calls as f64;
        let spent = cost(PLAN_USAGE, "claude") + calls * cost(TRIAGE_USAGE, "claude");
        assert_eq!(ran.budget().spent_output_tokens(), 40_000.0 + calls * 150.0);
        assert_eq!(
            ran.budget().input_tokens_seen(),
            200_000.0 + calls * 1_200.0
        );
        close(ran.first_slice(), DAILY_LIMIT_USD - spent);
        expect_nothing_recorded_unscoped();
    });
}

#[test]
fn admission_inside_another_runs_scope_spends_its_own_budget_not_that_runs() {
    run(async {
        let other = create_budget(1_000_000.0, 1_000.0, None);
        let image = Options {
            image: true,
            ..Options::default()
        };
        let ran = with_run_budget_async(Some(other.clone()), run_supervisor(image)).await;
        assert_eq!(other.spent_output_tokens(), 0.0);
        assert_eq!(ran.budget().spent_output_tokens(), 40_500.0);
    });
}

#[test]
fn a_declined_admission_keeps_its_grounding_spend_out_of_every_runs_budget_the_run_it_ran_in_included()
 {
    run(async {
        let other = create_budget(1_000_000.0, 1_000.0, None);
        let declined = Options {
            image: true,
            brain_declines: true,
            ..Options::default()
        };
        let ran = with_run_budget_async(Some(other.clone()), run_supervisor(declined)).await;
        assert_ne!(ran.decision.path(), "supervisor");
        assert_eq!(ran.vision_calls, 1, "admission never grounded the image");
        assert_eq!(other.spent_output_tokens(), 0.0);
        expect_nothing_recorded_unscoped();
    });
}
