//! `src/learning/pipeline/inline-detection.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn3_hooks_support;
mod lrn3_queue_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use lrn3_hooks_support::*;
use lrn3_queue_support::*;
use sb_contracts::AppError;
use sb_contracts::core::event_bus::ToolResultEvent;
use sb_contracts::learning::types::{DEFAULT_LEARNING_CONFIG, Instinct, InstinctType};
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::rag::types::{EmbeddingBatch, EmbeddingUsage};
use sb_js::JsString;
use sb_learning::learning::pipeline::learning_pipeline::LearningPipeline;
use sb_learning::learning::pipeline::learning_queue::LearningQueue;
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_rt::{sleep, use_virtual_time};

const SEQUENCE: [&str; 3] = ["file_read", "file_edit", "dotnet_build"];

fn config() -> sb_contracts::learning::types::LearningConfig {
    let mut config = DEFAULT_LEARNING_CONFIG.clone();
    config.enabled = true;
    config
}

fn ok(session: &str, tool: &str) -> ToolResultEvent {
    let mut made = event(session, None, tool, &[]);
    made.applied_instinct_ids = None;
    made
}

fn broke(session: &str) -> ToolResultEvent {
    let mut made = failed(
        ok(session, "dotnet_build"),
        "missing_type",
        "CS0246: The type 'Enemy' could not be found",
    );
    made.output = "Build failed".into();
    made.error_details.as_mut().unwrap().code = Some("CS0246".into());
    made
}

fn of_type(storage: &LearningStorage, kind: InstinctType) -> Vec<Instinct> {
    all(storage)
        .into_iter()
        .filter(|i| i.r#type == kind)
        .collect()
}

mod inline_detection_windows_are_per_session {
    use super::*;

    #[test]
    fn a_tool_sequence_repeated_inside_one_session_is_learned_control() {
        with_world(|w| async move {
            let p = pipeline_with(&w.storage, config(), None);
            for _ in 0..3 {
                for tool in SEQUENCE {
                    handle(&p, ok("chat-1", tool)).await;
                }
            }
            assert_eq!(of_type(&w.storage, InstinctType::WorkflowPattern).len(), 1);
            p.stop();
        });
    }

    #[test]
    fn a_sequence_that_only_exists_across_unrelated_chats_is_not_a_workflow() {
        with_world(|w| async move {
            let p = pipeline_with(&w.storage, config(), None);
            for _ in 0..3 {
                for (i, tool) in SEQUENCE.iter().enumerate() {
                    handle(&p, ok(&format!("chat-{i}"), tool)).await;
                }
            }
            assert!(of_type(&w.storage, InstinctType::WorkflowPattern).is_empty());
            p.stop();
        });
    }

    #[test]
    fn the_same_error_once_in_each_of_five_chats_is_not_a_recurring_error() {
        with_world(|w| async move {
            let p = pipeline_with(&w.storage, config(), None);
            for i in 0..5 {
                handle(&p, broke(&format!("chat-{i}"))).await;
            }
            assert!(of_type(&w.storage, InstinctType::ErrorPattern).is_empty());
            p.stop();
        });
    }
}

mod inline_instinct_creation_is_serialized_with_the_event_queue {
    use super::*;

    /// The embedder call inside a duplicate lookup, made slow, with the lookups counted. The
    /// embedding queue's batches (`trigger action` of a stored rule) answer at once.
    struct SlowLookups {
        storage: LearningStorage,
        texts: RefCell<Vec<JsString>>,
        concurrent: Cell<u32>,
        max: Cell<u32>,
    }

    impl SlowLookups {
        fn is_batch(&self, text: &JsString) -> bool {
            all(&self.storage).iter().any(|i| {
                let mut stored = i.trigger_pattern.clone();
                stored.push_str(" ");
                stored.push(&i.action);
                stored == *text
            })
        }
    }

    #[async_trait::async_trait(?Send)]
    impl IEmbeddingProvider for SlowLookups {
        fn name(&self) -> String {
            "slow-lookups".to_owned()
        }

        fn dimensions(&self) -> f64 {
            2.0
        }

        async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
            let embeddings = vec![vec![1.0, 0.0]; texts.len()];
            if !texts.iter().all(|t| self.is_batch(t)) {
                self.texts.borrow_mut().extend(texts);
                self.concurrent.set(self.concurrent.get() + 1);
                self.max.set(self.max.get().max(self.concurrent.get()));
                sleep(250.0).await;
                self.concurrent.set(self.concurrent.get() - 1);
            }
            Ok(EmbeddingBatch {
                embeddings,
                usage: EmbeddingUsage {
                    total_tokens: 0.0,
                    prompt_tokens: None,
                },
                model: None,
                dimensions: None,
            })
        }
    }

    fn created_once(events: fn() -> Vec<ToolResultEvent>, kind: InstinctType) {
        with_world(move |w| async move {
            use_virtual_time();
            let lookups = Rc::new(SlowLookups {
                storage: w.storage.clone(),
                texts: RefCell::default(),
                concurrent: Cell::new(0),
                max: Cell::new(0),
            });
            let p = LearningPipeline::new(
                w.storage.clone(),
                config(),
                Some(lookups.clone()),
                None,
                None,
            )
            .unwrap();
            let queue = LearningQueue::default();
            for event in events() {
                enqueue_event(&queue, &p, event);
            }
            drain_signal(&queue).await;
            shutdown_within(&queue, 1000.0).await;

            assert_eq!(lookups.texts.borrow().len(), 2);
            assert_eq!(lookups.max.get(), 1);
            assert_eq!(of_type(&w.storage, kind).len(), 1);
            p.stop();
        });
    }

    #[test]
    fn two_queued_events_that_detect_the_same_workflow_create_it_once() {
        // From the 9th call on, every event sees read->read->read 3+ times.
        let events = || (0..10).map(|_| ok("chat-1", "file_read")).collect();
        created_once(events, InstinctType::WorkflowPattern);
    }

    #[test]
    fn two_queued_events_that_detect_the_same_recurring_error_create_it_once() {
        // From the 5th failure on, every event qualifies.
        let events = || (0..6).map(|_| broke("chat-1")).collect();
        created_once(events, InstinctType::ErrorPattern);
    }
}
