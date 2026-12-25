//! `src/learning/chains/chain-validator.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn4_mock;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use lrn4_mock::*;
use sb_contracts::AppError;
use sb_contracts::core::event_bus::{ChainExecutionEvent, ChainValidatedEvent, LearningEvent};
use sb_contracts::learning::chains::chain_types::{RollbackFinalState, RollbackReport};
use sb_contracts::learning::types::Instinct;
use sb_js::JsString;
use sb_learning::learning::chains::ChainValidator;
use sb_learning::learning::chains::chain_validator::{ChainValidatorDeps, UpdateConfidence};

/// `updateConfidence`: answers the queued instincts, then whatever it was given.
#[derive(Default)]
struct Scorer {
    answers: RefCell<VecDeque<Instinct>>,
    calls: RefCell<Vec<(Instinct, bool)>>,
}

impl UpdateConfidence for Scorer {
    fn update_confidence(&self, instinct: &Instinct, success: bool) -> Result<Instinct, AppError> {
        self.calls.borrow_mut().push((instinct.clone(), success));
        Ok(self
            .answers
            .borrow_mut()
            .pop_front()
            .unwrap_or_else(|| instinct.clone()))
    }
}

#[derive(Default)]
struct Deps {
    storage: Rc<Storage>,
    scorer: Rc<Scorer>,
    bus: Rc<Bus>,
    status_updates: Rc<RefCell<Vec<Instinct>>>,
    deprecated: Rc<RefCell<Vec<JsString>>>,
}

impl Deps {
    fn validator(&self) -> ChainValidator {
        let updates = self.status_updates.clone();
        let deprecated = self.deprecated.clone();
        ChainValidator::new(ChainValidatorDeps {
            storage: self.storage.clone(),
            confidence_scorer: self.scorer.clone(),
            event_bus: self.bus.clone(),
            update_instinct_status: Rc::new(move |i| {
                updates.borrow_mut().push(i.clone());
                Ok(())
            }),
            on_chain_deprecated: Rc::new(move |name| {
                deprecated.borrow_mut().push(name.clone());
                Ok(())
            }),
            max_age_days: 30.0,
        })
    }

    fn holds(&self, instinct: &Instinct) {
        *self.storage.instincts.borrow_mut() = vec![instinct.clone()];
    }

    fn answers<const N: usize>(&self, instincts: [&Instinct; N]) {
        self.scorer
            .answers
            .borrow_mut()
            .extend(instincts.map(Clone::clone));
    }

    fn re_reads(&self, instinct: &Instinct) {
        *self.storage.re_read.borrow_mut() = Some(instinct.clone());
    }

    fn scored(&self) -> usize {
        self.scorer.calls.borrow().len()
    }

    /// Validates `test_chain` over file_read, file_write.
    fn validate(&self, instinct_id: &str) {
        self.validator()
            .validate_post_synthesis(
                &"test_chain".into(),
                &["file_read".into(), "file_write".into()],
                instinct_id,
            )
            .unwrap();
    }

    fn handle(&self, event: &ChainExecutionEvent) {
        self.validator().handle_chain_executed(event).unwrap();
    }

    fn validated(&self) -> ChainValidatedEvent {
        self.bus
            .events
            .borrow()
            .iter()
            .find_map(|e| match e {
                LearningEvent::ChainValidated(e) => Some(e.clone()),
                _ => None,
            })
            .expect("a chain:validated event")
    }
}

const ID: &str = "instinct_test_001";

fn chain(status: &str, confidence: f64) -> Instinct {
    instinct(
        ID,
        "test_chain",
        status,
        confidence,
        r#"{"toolSequence":["file_read","file_write"]}"#,
    )
}

fn at(confidence: f64) -> Instinct {
    chain("active", confidence)
}

fn event(success: bool) -> ChainExecutionEvent {
    ChainExecutionEvent {
        chain_name: "test_chain".to_owned(),
        success,
        step_results: Vec::new(),
        total_duration_ms: 100.0,
        timestamp: sb_rt::date_now(),
        parallel_branches: None,
        cancelled_steps: None,
        rollback_report: None,
        forward_recovery: None,
    }
}

fn rolled_back(final_state: RollbackFinalState) -> ChainExecutionEvent {
    ChainExecutionEvent {
        rollback_report: Some(RollbackReport {
            steps_completed: vec!["step_0".into()],
            steps_rolled_back: Vec::new(),
            rollback_failures: Vec::new(),
            final_state,
        }),
        ..event(false)
    }
}

/// The instinct is scored from `from`, with a lower confidence at each call.
fn penalised(from: f64, answers: &[f64]) -> (Deps, Instinct) {
    let deps = Deps::default();
    let instinct = at(from);
    deps.holds(&instinct);
    for &confidence in answers {
        deps.answers([&at(confidence)]);
    }
    deps.re_reads(&at(answers[answers.len() - 1]));
    (deps, instinct)
}

mod chain_validator {
    mod validatepostsynthesis_intel_05 {
        use crate::*;

        /// A validator of an instinct whose chain ran in one trajectory, scored to `to`.
        fn one_match(to: f64, success: bool) -> Deps {
            let deps = Deps::default();
            deps.holds(&at(0.5));
            *deps.storage.trajectories.borrow_mut() =
                vec![trajectory(&["file_read", "file_write", "deploy"], success)];
            deps.answers([&at(to)]);
            deps
        }

        #[test]
        fn updates_instinct_confidence_for_matching_trajectories() {
            let deps = one_match(0.55, true);

            deps.validate(ID);

            assert_eq!(deps.scorer.calls.borrow()[0], (at(0.5), true));
            assert_eq!(*deps.storage.updated.borrow(), [at(0.55)]);
        }

        #[test]
        fn returns_early_when_no_matching_trajectories_exist() {
            let deps = Deps::default();
            deps.holds(&at(0.5));
            *deps.storage.trajectories.borrow_mut() =
                vec![trajectory(&["git_status", "git_commit"], true)];

            deps.validate(ID);

            assert_eq!(deps.scored(), 0);
            assert!(deps.storage.updated.borrow().is_empty());
            let event = deps.validated();
            assert_eq!(event.chain_name, "test_chain");
            assert_eq!(event.validation_count, 0.0);
            assert!(!event.deprecated);
        }

        #[test]
        fn returns_early_when_instinct_is_not_found() {
            let deps = Deps::default();

            deps.validate("instinct_missing");

            assert!(deps.storage.queries.borrow().is_empty());
            assert_eq!(deps.scored(), 0);
        }

        #[test]
        fn emits_chain_validated_event_with_correct_payload() {
            let deps = one_match(0.55, true);

            deps.validate(ID);

            let event = deps.validated();
            assert_eq!(event.chain_name, "test_chain");
            assert_eq!(event.validation_count, 1.0);
            assert_eq!(event.resulting_confidence, 0.55);
            assert!(!event.deprecated);
        }

        #[test]
        fn triggers_deprecation_when_confidence_drops_below_0_3() {
            let deps = one_match(0.2, false);

            deps.validate(ID);

            assert_eq!(
                *deps.deprecated.borrow(),
                ["test_chain".into()] as [JsString; 1]
            );
            assert!(deps.validated().deprecated);
        }

        #[test]
        fn handles_multiple_matching_trajectories() {
            let deps = Deps::default();
            deps.holds(&at(0.5));
            *deps.storage.trajectories.borrow_mut() = vec![
                trajectory(&["file_read", "file_write", "deploy"], true),
                trajectory(&["init", "file_read", "file_write"], true),
                trajectory(&["git_status", "git_commit"], true),
            ];
            deps.answers([&at(0.55), &at(0.6)]);

            deps.validate(ID);

            assert_eq!(deps.scored(), 2);
            let event = deps.validated();
            assert_eq!(event.validation_count, 2.0);
            assert_eq!(event.resulting_confidence, 0.6);
        }
    }

    mod handlechainexecuted_intel_06 {
        use crate::*;

        fn scored_to(confidence: f64) -> Deps {
            let deps = Deps::default();
            deps.holds(&at(0.5));
            deps.answers([&at(confidence)]);
            deps.re_reads(&at(confidence));
            deps
        }

        #[test]
        fn updates_confidence_on_success() {
            let deps = scored_to(0.55);

            run_event(&deps, true);

            assert_eq!(deps.scorer.calls.borrow()[0], (at(0.5), true));
            assert_eq!(*deps.storage.updated.borrow(), [at(0.55)]);
        }

        fn run_event(deps: &Deps, success: bool) {
            deps.handle(&event(success));
        }

        #[test]
        fn updates_confidence_on_failure() {
            let deps = scored_to(0.4);

            run_event(&deps, false);

            assert_eq!(deps.scorer.calls.borrow()[0], (at(0.5), false));
        }

        fn skipped(status: &str) {
            let deps = Deps::default();
            deps.holds(&chain(status, 0.5));

            run_event(&deps, true);

            assert_eq!(deps.scored(), 0);
            assert!(deps.storage.updated.borrow().is_empty());
        }

        #[test]
        fn skips_permanent_instincts() {
            skipped("permanent");
        }

        #[test]
        fn skips_deprecated_instincts() {
            skipped("deprecated");
        }

        #[test]
        fn calls_updateinstinctstatus_for_lifecycle_management() {
            let deps = scored_to(0.55);

            run_event(&deps, true);

            assert_eq!(*deps.status_updates.borrow(), [at(0.55)]);
        }

        #[test]
        fn calls_onchaindeprecated_when_instinct_becomes_deprecated() {
            let deps = scored_to(0.2);
            deps.re_reads(&chain("deprecated", 0.2));

            run_event(&deps, false);

            assert_eq!(
                *deps.deprecated.borrow(),
                ["test_chain".into()] as [JsString; 1]
            );
        }

        #[test]
        fn does_nothing_for_unknown_chain_name() {
            let deps = Deps::default();

            deps.handle(&ChainExecutionEvent {
                chain_name: "nonexistent_chain".to_owned(),
                ..event(true)
            });

            assert_eq!(deps.scored(), 0);
            assert!(deps.storage.updated.borrow().is_empty());
            assert!(deps.status_updates.borrow().is_empty());
        }
    }

    mod handlechainexecuted_rollback_confidence_penalty {
        use crate::*;

        #[test]
        fn applies_double_confidence_penalty_when_rollbackreport_present_fully_rolled_back() {
            let (deps, instinct) = penalised(0.6, &[0.5, 0.4]);

            deps.handle(&rolled_back(RollbackFinalState::FullyRolledBack));

            assert_eq!(
                *deps.scorer.calls.borrow(),
                [(instinct, false), (at(0.5), false)]
            );
        }

        #[test]
        fn applies_triple_confidence_penalty_when_rollbackreport_finalstate_is_rollback_failed() {
            let (deps, _) = penalised(0.7, &[0.6, 0.5, 0.4]);

            deps.handle(&rolled_back(RollbackFinalState::RollbackFailed));

            assert_eq!(deps.scored(), 3);
        }

        #[test]
        fn applies_triple_confidence_penalty_when_rollbackreport_finalstate_is_partially_rolled_back()
         {
            let (deps, _) = penalised(0.7, &[0.6, 0.5, 0.4]);

            deps.handle(&rolled_back(RollbackFinalState::PartiallyRolledBack));

            assert_eq!(deps.scored(), 3);
        }

        #[test]
        fn applies_single_standard_penalty_when_forwardrecovery_true_no_extra_penalty() {
            let (deps, instinct) = penalised(0.6, &[0.5]);

            deps.handle(&ChainExecutionEvent {
                forward_recovery: Some(true),
                ..event(false)
            });

            assert_eq!(*deps.scorer.calls.borrow(), [(instinct, false)]);
        }

        #[test]
        fn does_not_change_behavior_for_events_without_rollbackreport_no_regression() {
            let (deps, _) = penalised(0.6, &[0.5]);

            deps.handle(&event(false));

            assert_eq!(deps.scored(), 1);
        }

        #[test]
        fn triggers_deprecation_cascade_when_rollback_penalties_drop_confidence_below_threshold() {
            let (deps, _) = penalised(0.35, &[0.28, 0.2]);
            deps.re_reads(&chain("deprecated", 0.2));

            deps.handle(&rolled_back(RollbackFinalState::FullyRolledBack));

            assert_eq!(
                *deps.deprecated.borrow(),
                ["test_chain".into()] as [JsString; 1]
            );
        }
    }
}
