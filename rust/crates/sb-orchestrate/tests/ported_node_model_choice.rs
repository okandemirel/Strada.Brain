//! `supervisor/node-model-choice.test.ts`: which supervisor nodes try a new model, with the real
//! selector, chooser, roster and matcher.

#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_config::config::model_selection_settings::{ModelSelectionConfig, ModelSelectionMode};
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::RoutingPreset;
use sb_contracts::agents::providers::provider_core_interface::ServedModel;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::goals::types::{GoalNode, GoalStatus};
use sb_goals::supervisor::supervisor_types::TaggedGoalNode;
use sb_kernel::agent_core::routing::routing_presets::routing_preset;
use sb_orchestrate::supervisor::capability_matcher::CapabilityMatcher;
use sb_orchestrate::supervisor::node_model_choice::{NodeRun, supervisor_node_choice};
use sb_providers::agents::providers::provider_registry::ProbeProvider;
use sb_providers::agents::providers::selection::model_chooser::{
    ChooserDeps, ModelPick, RosterChooser, SeatModel,
};
use sb_providers::agents::providers::selection::model_roster::{ModelRosterStore, ProbeVerdict};
use sb_providers::agents::providers::selection::model_selector::{
    ModelSelector, PickedProviders, install_model_selector,
};
use sb_providers::agents::providers::selection::owner_limits::{
    OwnerLimits, OwnerLimitsDeps, PriceOf,
};
use sb_providers::agents::providers::selection::probe_seats::{ConfiguredSeat, ProbeSeats};
use sb_testkit::tests::helpers::usage_ledger_harness::scripted_provider;
use sb_values::common::cost_model::ModelRates;

const SEAT: &str = "opencode";

struct Seats;

impl ProbeSeats for Seats {
    fn list(&self) -> Vec<ConfiguredSeat> {
        vec![ConfiguredSeat {
            seat: SEAT.to_owned(),
            configured_model: "own-model".to_owned(),
        }]
    }
    fn sends_schema(&self, _: &str) -> bool {
        true
    }
    fn create(&self, _: &str, _: &str) -> Option<ProbeProvider> {
        None
    }
}

/// `{ buildPickedProvider: () => ({}) }`.
struct Picked;

impl PickedProviders for Picked {
    fn can_build_picked(&self) -> bool {
        true
    }
    fn build_picked_provider(
        &self,
        _: &ModelPick,
        _: &SeatModel,
        _: Option<&[String]>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(Some(Rc::new(scripted_provider(
            "picked",
            Vec::new(),
            false,
        ))))
    }
}

/// Installs the selector; what it returns uninstalls it.
fn install(roster: &Rc<ModelRosterStore>) -> Box<dyn Fn()> {
    let listed = ["own-model", "new-model"].map(str::to_owned);
    roster.sync(SEAT, &listed, 1.0).unwrap();
    let passed = ProbeVerdict::Passed {
        response_format: None,
    };
    roster.record(SEAT, "new-model", &passed, 1.0).unwrap();
    let price: PriceOf = Rc::new(|_, _| {
        Some(ModelRates {
            input: 1.0,
            output: 1.0,
        })
    });
    let seats = Rc::new(Seats);
    let limits = OwnerLimits::new(OwnerLimitsDeps {
        settings: ModelSelectionConfig {
            mode: ModelSelectionMode::Auto,
            pins: Vec::new(),
            exclude: Vec::new(),
            price_ceiling: None,
            probes_per_day: 3.0,
        },
        seats: seats.clone(),
        configured_specs: Vec::new(),
        price: price.clone(),
    });
    let chooser = RosterChooser::new(ChooserDeps {
        limits: Rc::new(limits),
        seats,
        served: Box::new(move |_| {
            listed
                .iter()
                .map(|id| ServedModel {
                    id: id.clone(),
                    r#type: None,
                    created_at: None,
                    context_window: None,
                    max_output: None,
                    status: None,
                })
                .collect()
        }),
        roster: roster.clone(),
        records: Box::new(|| Ok(Vec::new())),
        price,
        facts: Box::new(|_, _| None),
        available: Box::new(|_| true),
        weights: Box::new(|| routing_preset(RoutingPreset::Balanced)),
        now: Box::new(|| 2.0),
    });
    install_model_selector(Rc::new(ModelSelector::new(
        Rc::new(chooser),
        Box::new(|_| Ok(())),
        Rc::new(|| 2.0),
    )))
}

fn node(id: &str, task: &str) -> GoalNode {
    GoalNode {
        id: id.to_owned(),
        parent_id: None,
        task: task.into(),
        depends_on: Vec::new(),
        depth: 0.0,
        status: GoalStatus::Pending,
        result: None,
        error: None,
        created_at: 0.0,
        updated_at: 0.0,
        started_at: None,
        completed_at: None,
        retry_count: None,
        redecomposition_count: None,
        review_status: None,
        review_iterations: None,
    }
}

/// The models five nodes of this task are given, profiled as the supervisor profiles them.
fn assigned(task: &'static str) -> Vec<String> {
    sb_rt::run(async move {
        let dir = sb_replay::TempDir::new().unwrap();
        sb_log::create_logger("error", &dir.join("test.log")).unwrap();
        let roster =
            Rc::new(ModelRosterStore::new(sb_sqlite::Db::spawn().unwrap(), ":memory:").unwrap());
        let uninstall = install(&roster);
        let choose = supervisor_node_choice(Rc::new(Picked));
        let capability_profile = CapabilityMatcher::new(None).match_heuristic(&node("n", task));
        let models = (0..5)
            .map(|i| {
                let tagged = TaggedGoalNode {
                    node: node(&format!("n{i}"), task),
                    capability_profile: capability_profile.clone(),
                    time_budget_notice: None,
                    assigned_provider: Some(SEAT.to_owned()),
                    assigned_model: Some("own-model".to_owned()),
                };
                let run = NodeRun {
                    chat_id: "owner".to_owned(),
                    task_run_id: Some(format!("{task}-{i}")),
                };
                choose(tagged, &run).unwrap().assigned_model.unwrap()
            })
            .collect();
        uninstall();
        roster.close();
        models
    })
    .unwrap()
}

const TRIED: [&str; 5] = [
    "own-model",
    "own-model",
    "own-model",
    "own-model",
    "new-model",
];

macro_rules! tried {
    ($($name:ident: $task:literal,)*) => {$(
        #[test]
        fn $name() {
            assert_eq!(assigned($task), TRIED);
        }
    )*};
}

macro_rules! not_tried {
    ($($name:ident: $task:literal,)*) => {$(
        #[test]
        fn $name() {
            assert!(!assigned($task).contains(&"new-model".to_owned()));
        }
    )*};
}

tried! {
    ordinary_work_does_though_its_profile_prefers_quality_implement_a_method_that_adds_up_the_lamp_hours:
        "Implement a method that adds up the lamp hours.",
    ordinary_work_does_though_its_profile_prefers_quality_create_the_lamp_counter_service:
        "Create the lamp counter service.",
    ordinary_work_does_though_its_profile_prefers_quality_refactor_the_lamp_counter:
        "Refactor the lamp counter.",
    ordinary_work_does_though_its_profile_prefers_quality_debug_the_lamp_counter_crash:
        "Debug the lamp counter crash.",
}

not_tried! {
    work_whose_task_names_a_risk_does_not_implement_the_security_check_of_the_lamp_counter:
        "Implement the security check of the lamp counter.",
    work_whose_task_names_a_risk_does_not_fix_the_production_crash_of_the_lamp_counter:
        "Fix the production crash of the lamp counter.",
}
