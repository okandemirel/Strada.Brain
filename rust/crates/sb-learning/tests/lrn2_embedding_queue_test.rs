//! `src/learning/pipeline/embedding-queue.test.ts`.
//!
//! The mocked storage is a real one: what `updateInstinctEmbedding` was called with is read
//! back from the rows. There are no fake timers, so the window is waited out.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn2_a;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use lrn2_a::*;
use sb_contracts::AppError;
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::rag::types::{EmbeddingBatch, EmbeddingUsage};
use sb_js::JsString;
use sb_learning::learning::pipeline::embedding_queue::EmbeddingQueue;
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_rt::sleep;

#[derive(Default)]
struct Provider {
    calls: RefCell<Vec<Vec<JsString>>>,
    /// The next answers; with none left, a vector of the index for every text.
    answers: RefCell<VecDeque<Result<Vec<Vec<f64>>, AppError>>>,
}

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Provider {
    fn name(&self) -> String {
        "test-provider".to_owned()
    }

    fn dimensions(&self) -> f64 {
        768.0
    }

    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        self.calls.borrow_mut().push(texts.clone());
        let next = self.answers.borrow_mut().pop_front();
        let embeddings = match next {
            Some(answer) => answer?,
            None => (0..texts.len()).map(|i| vec![i as f64; 768]).collect(),
        };
        Ok(EmbeddingBatch {
            embeddings,
            usage: EmbeddingUsage {
                total_tokens: texts.len() as f64 * 10.0,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

const IDS: [&str; 6] = [
    "instinct-1",
    "id-a",
    "id-b",
    "id-fail",
    "id-ok",
    "id-discard",
];

fn with_queue<F, Fut>(test: F)
where
    F: FnOnce(EmbeddingQueue, Rc<Provider>, LearningStorage) -> Fut + 'static,
    Fut: Future<Output = ()> + 'static,
{
    with_storage(|storage| {
        for id in IDS {
            let rule = instinct(id, id, "noted", 0.5);
            storage.create_instinct(&rule, None).unwrap();
        }
        let provider = Rc::new(Provider::default());
        let queue = EmbeddingQueue::new(provider.clone(), storage.clone());
        let done = queue.clone();
        let body = test(queue, provider, storage);
        async move {
            body.await;
            done.shutdown();
        }
    });
}

fn vector(storage: &LearningStorage, id: &str) -> Option<Vec<f64>> {
    storage.get_instinct(id).unwrap().unwrap().embedding
}

/// The instincts that have a vector.
fn embedded(storage: &LearningStorage) -> usize {
    IDS.iter()
        .filter(|id| vector(storage, id).is_some())
        .count()
}

/// Past the batch window.
async fn window() {
    sleep(700.0).await;
}

fn texts(list: &[&str]) -> Vec<JsString> {
    list.iter().map(|t| (*t).into()).collect()
}

fn close(got: Option<Vec<f64>>, expected: &[f64]) {
    let got = got.expect("no vector was stored");
    assert_eq!(got.len(), expected.len());
    for (a, b) in got.iter().zip(expected) {
        assert!((a - b).abs() < 1e-6, "{got:?} != {expected:?}");
    }
}

#[test]
fn enqueue_does_not_immediately_call_embed_waits_for_batch_window() {
    with_queue(|queue, provider, _| async move {
        queue.enqueue("instinct-1", "trigger pattern action text".into());
        assert!(provider.calls.borrow().is_empty());
        sleep(100.0).await;
        assert!(provider.calls.borrow().is_empty());
    });
}

#[test]
fn after_500ms_flush_is_called_automatically_and_embeds_all_queued_items_in_one_embed_call() {
    with_queue(|queue, provider, _| async move {
        queue.enqueue("instinct-1", "first trigger action".into());
        queue.enqueue("instinct-2", "second trigger action".into());
        queue.enqueue("instinct-3", "third trigger action".into());

        window().await;

        assert_eq!(
            *provider.calls.borrow(),
            vec![texts(&[
                "first trigger action",
                "second trigger action",
                "third trigger action",
            ])]
        );
    });
}

#[test]
fn flush_calls_storage_update_instinct_embedding_id_embedding_for_each_successfully_embedded_item()
{
    with_queue(|queue, provider, storage| async move {
        provider
            .answers
            .borrow_mut()
            .push_back(Ok(vec![vec![0.1, 0.2, 0.3], vec![0.4, 0.5, 0.6]]));

        queue.enqueue("id-a", "text a".into());
        queue.enqueue("id-b", "text b".into());

        window().await;

        assert_eq!(embedded(&storage), 2);
        close(vector(&storage, "id-a"), &[0.1, 0.2, 0.3]);
        close(vector(&storage, "id-b"), &[0.4, 0.5, 0.6]);
    });
}

#[test]
fn if_embed_throws_instincts_are_not_lost_error_is_logged_queue_continues() {
    with_queue(|queue, provider, storage| async move {
        provider
            .answers
            .borrow_mut()
            .push_back(Err(AppError::new("API rate limit")));

        queue.enqueue("id-fail", "this will fail".into());
        window().await;
        assert_eq!(embedded(&storage), 0);

        provider
            .answers
            .borrow_mut()
            .push_back(Ok(vec![vec![1.0, 2.0, 3.0]]));
        queue.enqueue("id-ok", "this will succeed".into());
        window().await;

        assert_eq!(provider.calls.borrow().len(), 2);
        close(vector(&storage, "id-ok"), &[1.0, 2.0, 3.0]);
    });
}

#[test]
fn multiple_enqueue_calls_within_the_batch_window_are_collected_into_a_single_embed_call() {
    with_queue(|queue, provider, _| async move {
        queue.enqueue("id-1", "text 1".into());
        sleep(100.0).await;
        queue.enqueue("id-2", "text 2".into());
        sleep(100.0).await;
        queue.enqueue("id-3", "text 3".into());
        window().await;

        assert_eq!(
            *provider.calls.borrow(),
            vec![texts(&["text 1", "text 2", "text 3"])]
        );
    });
}

#[test]
fn shutdown_clears_the_timer_and_discards_pending_items() {
    with_queue(|queue, provider, _| async move {
        queue.enqueue("id-discard", "will be discarded".into());
        queue.shutdown();
        sleep(1000.0).await;
        assert!(provider.calls.borrow().is_empty());
    });
}

#[test]
fn enqueue_after_shutdown_does_nothing_no_crash() {
    with_queue(|queue, provider, _| async move {
        queue.shutdown();
        queue.enqueue("id-after", "after shutdown".into());
        window().await;
        assert!(provider.calls.borrow().is_empty());
    });
}

#[test]
fn flush_with_empty_queue_is_a_no_op() {
    with_queue(|queue, provider, storage| async move {
        window().await;
        queue.flush().await;
        assert!(provider.calls.borrow().is_empty());
        assert_eq!(embedded(&storage), 0);
    });
}
