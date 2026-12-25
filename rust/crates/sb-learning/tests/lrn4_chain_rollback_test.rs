//! `src/learning/chains/chain-rollback.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn4_mock;

use std::rc::Rc;

use lrn4_mock::*;
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::learning::chains::chain_types::{
    RollbackFinalState, RollbackReport, RollbackStepState,
};
use sb_js::JsString;
use sb_learning::learning::chains::execute_rollback;
use sb_learning::learning::chains::mapping::StepOutputs;

const METADATA: &str = r#"{"version":2,"toolSequence":["tool_a","tool_b","tool_c"],"steps":[
  {"stepId":"step_0","toolName":"tool_a","dependsOn":[],"reversible":true,
   "compensatingAction":{"toolName":"undo_a","inputMappings":{"path":"outputPath"}}},
  {"stepId":"step_1","toolName":"tool_b","dependsOn":["step_0"],"reversible":true,
   "compensatingAction":{"toolName":"undo_b","inputMappings":{"id":"recordId"}}},
  {"stepId":"step_2","toolName":"tool_c","dependsOn":["step_1"],"reversible":false}],
  "parameterMappings":[],"isFullyReversible":false,"successRate":0.9,"occurrences":10}"#;

const OUTPUT_0: (&str, &str) = ("step_0", r#"{"outputPath":"/tmp/file"}"#);
const OUTPUT_1: (&str, &str) = ("step_1", r#"{"recordId":"rec_123"}"#);

async fn rollback(
    registry: Rc<Registry>,
    bus: Rc<Bus>,
    completed: &[&str],
    outputs: &[(&str, &str)],
) -> RollbackReport {
    let mut step_outputs = StepOutputs::default();
    for (id, output) in outputs {
        step_outputs.set((*id).into(), input(output));
    }
    execute_rollback(
        "test_chain".to_owned(),
        completed.iter().map(|&id| id.into()).collect(),
        step_outputs,
        Rc::new(v2_metadata(METADATA)),
        registry,
        context(),
        30000.0,
        bus,
    )
    .await
}

/// Both reversible steps completed, against `registry`.
fn rollback_both(registry: Registry) -> RollbackReport {
    run(async move {
        rollback(
            Rc::new(registry),
            Rc::default(),
            &["step_0", "step_1"],
            &[OUTPUT_0, OUTPUT_1],
        )
        .await
    })
}

fn step_ids(report: &RollbackReport) -> Vec<JsString> {
    report
        .steps_rolled_back
        .iter()
        .map(|r| r.step_id.clone())
        .collect()
}

fn all_ok() -> Registry {
    Registry::with(|_, _| ok("ok"))
}

mod execute_rollback_cases {
    use crate::*;

    #[test]
    fn should_rollback_completed_steps_with_valid_compensation_tools_in_reverse_order() {
        let report = rollback_both(all_ok());

        assert_eq!(report.final_state, RollbackFinalState::FullyRolledBack);
        assert_eq!(
            step_ids(&report),
            ["step_1".into(), JsString::from("step_0")]
        );
        assert!(report.rollback_failures.is_empty());
    }

    /// The original spies on `clearTimeout`. Here a timer left pending would move the virtual
    /// clock on while waiting for the loop to empty.
    #[test]
    fn clears_the_per_step_compensation_timeout_timer_no_timer_leak_m13() {
        run(async {
            let before = sb_rt::date_now();

            rollback(
                Rc::new(all_ok()),
                Rc::default(),
                &["step_0", "step_1"],
                &[OUTPUT_0, OUTPUT_1],
            )
            .await;
            sb_rt::idle().await;

            assert_eq!(sb_rt::date_now(), before);
        });
    }

    #[test]
    fn should_mark_step_as_rollbackfailed_on_compensation_tool_error_and_continue() {
        let report = rollback_both(Registry::with(|name, _| {
            if name == "undo_b" {
                thrown("compensation failed")
            } else {
                ok("ok")
            }
        }));

        assert_eq!(report.final_state, RollbackFinalState::PartiallyRolledBack);
        assert_eq!(
            step_ids(&report),
            ["step_1".into(), JsString::from("step_0")]
        );
        let steps = &report.steps_rolled_back;
        assert!(!steps[0].success);
        assert_eq!(steps[0].state, RollbackStepState::RollbackFailed);
        assert!(steps[1].success);
        assert!(report.rollback_failures.contains(&JsString::from("step_1")));
    }

    #[test]
    fn should_skip_steps_that_have_no_compensating_action_defined() {
        let report = run(async {
            rollback(
                Rc::new(all_ok()),
                Rc::default(),
                &["step_0", "step_2"],
                &[OUTPUT_0, ("step_2", "{}")],
            )
            .await
        });

        assert_eq!(step_ids(&report), [JsString::from("step_0")]);
    }

    #[test]
    fn should_emit_chain_rollback_event_with_correct_payload() {
        let bus: Rc<Bus> = Rc::default();
        let held = bus.clone();
        run(async move { rollback(Rc::new(all_ok()), held, &["step_0"], &[OUTPUT_0]).await });

        let events = bus.events.borrow();
        assert_eq!(events.len(), 1);
        let LearningEvent::ChainRollback(payload) = &events[0] else {
            panic!("chain:rollback");
        };
        assert_eq!(payload.chain_name, "test_chain");
        assert_eq!(payload.failed_step, JsString::from("step_0"));
        assert_eq!(payload.compensation_results.len(), 1);
        assert!(payload.total_duration_ms >= 0.0);
        assert!(payload.timestamp > 0.0);
    }

    #[test]
    fn should_return_immediately_with_empty_report_for_empty_completedstepids() {
        let report = run(async { rollback(Rc::new(all_ok()), Rc::default(), &[], &[]).await });

        assert!(report.steps_completed.is_empty());
        assert!(report.steps_rolled_back.is_empty());
        assert!(report.rollback_failures.is_empty());
        assert_eq!(report.final_state, RollbackFinalState::FullyRolledBack);
    }

    #[test]
    fn should_execute_rollback_in_reverse_completion_order() {
        let order: Rc<std::cell::RefCell<Vec<String>>> = Rc::default();
        let seen = order.clone();
        rollback_both(Registry::with(move |name, _| {
            seen.borrow_mut().push(name.to_owned());
            ok("ok")
        }));

        assert_eq!(*order.borrow(), ["undo_b", "undo_a"]);
    }

    #[test]
    fn should_report_rollback_failed_when_all_compensations_fail() {
        let report = rollback_both(Registry::with(|_, _| thrown("all fail")));

        assert_eq!(report.final_state, RollbackFinalState::RollbackFailed);
        assert_eq!(report.rollback_failures.len(), 2);
    }

    #[test]
    fn should_handle_compensation_timeout_by_marking_step_as_rollbackfailed() {
        let report = rollback_both(Registry::with(|name, _| {
            if name == "undo_b" {
                after(50.0, thrown("timeout"))
            } else {
                ok("ok")
            }
        }));

        let first = &report.steps_rolled_back[0];
        assert_eq!(first.step_id, JsString::from("step_1"));
        assert!(!first.success);
        assert_eq!(first.state, RollbackStepState::RollbackFailed);
        assert_eq!(report.final_state, RollbackFinalState::PartiallyRolledBack);
    }
}

mod execute_rollback_treats_an_error_result_as_a_failed_compensation_lrn_17 {
    use crate::*;

    #[test]
    fn a_compensation_that_returns_iserror_is_rollbackfailed_not_rolledback() {
        let report = rollback_both(Registry::with(|_, _| failed("Error: nothing to undo")));

        assert_eq!(report.final_state, RollbackFinalState::RollbackFailed);
        assert_eq!(
            report.rollback_failures,
            ["step_1".into(), JsString::from("step_0")]
        );
        assert!(
            report
                .steps_rolled_back
                .iter()
                .all(|r| r.state == RollbackStepState::RollbackFailed)
        );
    }
}
