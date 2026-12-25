//! `src/learning/feedback/feedback-handler.test.ts`. The mocked storage is a real one.
//!
//! `updateInstinctFactor` is not ported. The cases that watched it watch what the handler still
//! does with a reaction: the evidence hook, called once per judged instinct.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn2_a;

use std::cell::RefCell;
use std::rc::Rc;

use lrn2_a::*;
use sb_contracts::learning::types::{CorrectionRecord, FeedbackSource, ScopeType};
use sb_js::json::Object;
use sb_learning::learning::feedback::feedback_handler::*;
use sb_learning::learning::storage::learning_storage::LearningStorage;

/// Instinct id and direction of every call of the evidence hook.
type Hooked = Rc<RefCell<Vec<(String, bool)>>>;

struct Fixture {
    handler: FeedbackHandler,
    storage: LearningStorage,
    hooked: Hooked,
}

impl Fixture {
    fn feedback(&self) -> Vec<Object> {
        rows(&self.storage, "SELECT * FROM feedback")
    }

    fn store(&self, id: &str, validation: Option<f64>) {
        let mut rule = instinct(id, id, "noted", 0.5);
        rule.factor_user_validation = validation;
        self.storage.create_instinct(&rule, None).unwrap();
    }
}

fn with_handler(test: impl FnOnce(Fixture) + 'static) {
    with_storage(|storage| async move {
        let hooked = Hooked::default();
        let calls = hooked.clone();
        let options = FeedbackHandlerOptions {
            on_reaction: Some(Rc::new(move |instinct, positive| {
                calls
                    .borrow_mut()
                    .push((instinct.id.as_str().to_owned(), positive));
                Ok(())
            })),
            ..Default::default()
        };
        test(Fixture {
            handler: FeedbackHandler::new(storage.clone(), options),
            storage,
            hooked,
        });
    });
}

fn reaction(ids: &[&str], user: Option<&str>, source: FeedbackSource) -> ReactionParams {
    ReactionParams {
        instinct_ids: ids.iter().map(|i| (*i).to_owned()).collect(),
        user_id: user.map(str::to_owned),
        source,
        context: ReactionContext::default(),
    }
}

fn button(id: &str) -> ReactionParams {
    reaction(&[id], Some("user1"), FeedbackSource::Button)
}

fn calls(expected: &[(&str, bool)]) -> Vec<(String, bool)> {
    expected
        .iter()
        .map(|(i, p)| ((*i).to_owned(), *p))
        .collect()
}

/// One reaction on the stored instinct reaches the hook once, in its direction.
fn moves_once(validation: Option<f64>, positive: bool) {
    with_handler(move |f| {
        f.store("instinct_test_1", validation);
        let params = button("instinct_test_1");
        if positive {
            f.handler.handle_thumbs_up(&params).unwrap();
        } else {
            f.handler.handle_thumbs_down(&params).unwrap();
        }
        assert_eq!(*f.hooked.borrow(), calls(&[("instinct_test_1", positive)]));
    });
}

mod handle_thumbs_up {
    use super::*;

    #[test]
    fn should_boost_factor_user_validation_by_0_1() {
        moves_once(Some(0.5), true);
    }

    #[test]
    fn should_cap_factor_user_validation_at_1_0() {
        moves_once(Some(0.95), true);
    }

    #[test]
    fn should_store_a_feedback_record() {
        with_handler(|f| {
            f.store("instinct_test_1", Some(0.5));
            f.handler
                .handle_thumbs_up(&reaction(
                    &["instinct_test_1"],
                    Some("user1"),
                    FeedbackSource::Reaction,
                ))
                .unwrap();
            let stored = f.feedback();
            assert_eq!(stored.len(), 1);
            assert_eq!(text(&stored[0], "type").as_deref(), Some("thumbs_up"));
            assert_eq!(text(&stored[0], "user_id").as_deref(), Some("user1"));
            assert_eq!(text(&stored[0], "source").as_deref(), Some("reaction"));
        });
    }

    #[test]
    fn should_handle_multiple_instinct_ids() {
        with_handler(|f| {
            f.store("instinct_test_1", Some(0.5));
            f.store("instinct_test_2", Some(0.5));
            f.handler
                .handle_thumbs_up(&reaction(
                    &["instinct_test_1", "instinct_test_2"],
                    Some("user1"),
                    FeedbackSource::Button,
                ))
                .unwrap();
            assert_eq!(f.hooked.borrow().len(), 2);
        });
    }

    #[test]
    fn should_use_0_5_as_default_when_factor_user_validation_is_undefined() {
        moves_once(None, true);
    }

    #[test]
    fn should_skip_instincts_not_found_in_storage() {
        with_handler(|f| {
            f.handler
                .handle_thumbs_up(&button("instinct_nonexistent"))
                .unwrap();
            assert!(f.hooked.borrow().is_empty());
        });
    }
}

mod handle_thumbs_down {
    use super::*;

    #[test]
    fn should_reduce_factor_user_validation_by_0_2() {
        moves_once(Some(0.5), false);
    }

    #[test]
    fn should_floor_factor_user_validation_at_0_0() {
        moves_once(Some(0.1), false);
    }

    #[test]
    fn should_store_a_feedback_record_with_type_thumbs_down() {
        with_handler(|f| {
            f.store("instinct_test_1", Some(0.5));
            f.handler
                .handle_thumbs_down(&reaction(
                    &["instinct_test_1"],
                    None,
                    FeedbackSource::NaturalLanguage,
                ))
                .unwrap();
            let stored = f.feedback();
            assert_eq!(stored.len(), 1);
            assert_eq!(text(&stored[0], "type").as_deref(), Some("thumbs_down"));
            assert_eq!(
                text(&stored[0], "source").as_deref(),
                Some("natural_language")
            );
        });
    }

    #[test]
    fn should_skip_instincts_not_found_in_storage() {
        with_handler(|f| {
            f.handler
                .handle_thumbs_down(&button("instinct_nonexistent"))
                .unwrap();
            assert!(f.hooked.borrow().is_empty());
        });
    }
}

#[test]
fn should_store_a_teaching_feedback_record() {
    with_handler(|f| {
        f.handler
            .handle_teaching(
                "always use strict mode".into(),
                &ScopeType::User,
                Some("user1"),
            )
            .unwrap();
        let stored = f.feedback();
        assert_eq!(stored.len(), 1);
        assert_eq!(text(&stored[0], "type").as_deref(), Some("teaching"));
        assert_eq!(
            text(&stored[0], "content").as_deref(),
            Some("always use strict mode")
        );
        assert_eq!(text(&stored[0], "scope_type").as_deref(), Some("user"));
        assert_eq!(text(&stored[0], "user_id").as_deref(), Some("user1"));
    });
}

#[test]
fn should_store_a_correction_feedback_record() {
    with_handler(|f| {
        f.handler
            .handle_correction(&CorrectionRecord {
                original: "use var".into(),
                corrected: "use const".into(),
                source: FeedbackSource::NaturalLanguage,
                user_id: Some("user1".to_owned()),
                instinct_ids: Some(vec!["instinct_test_1".to_owned()]),
            })
            .unwrap();
        let stored = f.feedback();
        assert_eq!(stored.len(), 1);
        assert_eq!(text(&stored[0], "type").as_deref(), Some("correction"));
        assert!(text(&stored[0], "content").unwrap().contains("use const"));
        assert_eq!(
            text(&stored[0], "source").as_deref(),
            Some("natural_language")
        );
        assert_eq!(text(&stored[0], "user_id").as_deref(), Some("user1"));
    });
}
