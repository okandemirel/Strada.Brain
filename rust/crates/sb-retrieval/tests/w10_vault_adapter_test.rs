//! `tests/vault/embedding-adapter{,.batch}.test.ts`.

#![allow(clippy::unwrap_used)]

mod w10;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Value, stringify};
use sb_retrieval::vault::embedding_adapter::{
    ChunkToEmbed, EmbeddingAdapter, EmbeddingProvider, VectorHit, VectorStore,
};
use sb_rt::run;
use w10::with_env;

/// Records the size of each call; the call numbered `short_on` (from 1; 0 for every call) gives
/// one vector too few.
struct Provider {
    calls: RefCell<Vec<usize>>,
    short_on: Option<usize>,
}

fn provider(short_on: Option<usize>) -> Rc<Provider> {
    Rc::new(Provider {
        calls: RefCell::default(),
        short_on,
    })
}

impl EmbeddingProvider for Provider {
    fn model(&self) -> String {
        "count-v1".to_owned()
    }

    fn dim(&self) -> f64 {
        2.0
    }

    fn embed(&self, texts: Vec<JsString>) -> LocalFuture<'static, Result<Vec<Vec<f32>>, AppError>> {
        self.calls.borrow_mut().push(texts.len());
        let call = self.calls.borrow().len();
        let short = self.short_on.is_some_and(|at| at == 0 || at == call);
        let count = texts.len() - usize::from(short);
        let out = texts
            .iter()
            .take(count)
            .map(|t| vec![t.units().len() as f32, 0.0])
            .collect();
        Box::pin(async move { Ok(out) })
    }
}

#[derive(Default)]
struct Store {
    next: Cell<f64>,
    items: RefCell<Vec<(f64, Value)>>,
}

impl VectorStore for Store {
    fn add(&self, _: Vec<f32>, payload: Value) -> Result<f64, AppError> {
        self.next.set(self.next.get() + 1.0);
        self.items.borrow_mut().push((self.next.get(), payload));
        Ok(self.next.get())
    }

    fn remove(&self, id: f64) -> Result<(), AppError> {
        self.items.borrow_mut().retain(|e| e.0 != id);
        Ok(())
    }

    fn search(&self, _: Vec<f32>, k: f64) -> Result<Vec<VectorHit>, AppError> {
        Ok(self
            .items
            .borrow()
            .iter()
            .take(k as usize)
            .map(|(id, payload)| VectorHit {
                id: *id,
                score: 0.9,
                payload: Some(payload.clone()),
            })
            .collect())
    }

    fn clear(&self) -> Result<(), AppError> {
        self.items.borrow_mut().clear();
        Ok(())
    }

    fn semantic(&self) -> Option<bool> {
        None
    }
}

fn chunks(named: &[(&str, &str)]) -> Vec<ChunkToEmbed> {
    named
        .iter()
        .map(|(id, content)| ChunkToEmbed {
            chunk_id: (*id).to_owned(),
            content: JsString::from(*content),
        })
        .collect()
}

fn numbered(count: usize) -> Vec<ChunkToEmbed> {
    (0..count)
        .map(|i| ChunkToEmbed {
            chunk_id: format!("c{i}"),
            content: JsString::from(format!("text-{i}").as_str()),
        })
        .collect()
}

/// The ids of an `upsert_batch` as JSON, or the name of what it threw.
fn upsert(
    provider: &Rc<Provider>,
    store: &Rc<Store>,
    batch_size: Option<f64>,
    input: Vec<ChunkToEmbed>,
) -> Result<String, String> {
    let adapter = EmbeddingAdapter::new(provider.clone(), store.clone(), batch_size);
    let out = Rc::new(RefCell::new(None));
    let result = out.clone();
    run(async move {
        let done = adapter.upsert_batch(&input).await;
        *result.borrow_mut() = Some(
            done.map(|ids| stringify(&Value::Object(ids)).unwrap())
                .map_err(|e| e.name),
        );
    })
    .unwrap();
    out.take().unwrap()
}

// -- embedding-adapter.test.ts --------------------------------------------------------------------

#[test]
fn upsert_batch_embeds_and_returns_hnsw_ids() {
    let store = Rc::new(Store::default());
    let input = chunks(&[("c1", "alpha"), ("c2", "beta")]);
    let ids = upsert(&provider(None), &store, None, input);
    assert_eq!(ids.unwrap(), r#"{"c1":1,"c2":2}"#);
    assert_eq!(store.items.borrow().len(), 2);
}

#[test]
fn remove_deletes_from_the_vector_store() {
    let store = Rc::new(Store::default());
    upsert(&provider(None), &store, None, chunks(&[("c1", "alpha")])).unwrap();
    let adapter = EmbeddingAdapter::new(provider(None), store.clone(), None);
    adapter.remove(1.0).unwrap();
    assert!(store.items.borrow().is_empty());
}

#[test]
fn search_returns_hits_with_the_chunk_id_payload() {
    let store = Rc::new(Store::default());
    upsert(&provider(None), &store, None, chunks(&[("c1", "alpha")])).unwrap();
    let adapter = EmbeddingAdapter::new(provider(None), store.clone(), None);
    run(async move {
        let hits = adapter.search(&JsString::from("alpha"), 5.0).await;
        let payload = hits[0].payload.as_ref().unwrap();
        assert_eq!(stringify(payload).unwrap(), r#"{"chunkId":"c1"}"#);
    })
    .unwrap();
}

// -- embedding-adapter.batch.test.ts --------------------------------------------------------------

const BATCH: &str = "VAULT_EMBED_BATCH_SIZE";

#[test]
fn splits_a_large_input_into_several_embed_calls() {
    let (provider, store) = (provider(None), Rc::new(Store::default()));
    let ids = upsert(&provider, &store, Some(4.0), numbered(10)).unwrap();
    assert_eq!(ids.matches(':').count(), 10);
    assert_eq!(*provider.calls.borrow(), [4, 4, 2]);
    assert_eq!(store.items.borrow().len(), 10);
}

#[test]
fn honours_the_batch_size_variable() {
    with_env("honours_the_batch_size_variable", BATCH, Some("3"), || {
        let provider = provider(None);
        upsert(&provider, &Rc::new(Store::default()), None, numbered(7)).unwrap();
        assert_eq!(*provider.calls.borrow(), [3, 3, 1]);
    });
}

#[test]
fn throws_a_mismatch_error_for_fewer_vectors_than_inputs() {
    let store = Rc::new(Store::default());
    let done = upsert(&provider(Some(0)), &store, Some(5.0), numbered(5));
    assert_eq!(done.unwrap_err(), "EmbeddingBatchMismatchError");
    assert!(store.items.borrow().is_empty());
}

#[test]
fn does_not_commit_earlier_batches_when_a_later_one_mismatches() {
    let store = Rc::new(Store::default());
    let done = upsert(&provider(Some(2)), &store, Some(3.0), numbered(6));
    assert_eq!(done.unwrap_err(), "EmbeddingBatchMismatchError");
    assert!(store.items.borrow().is_empty());
}

#[test]
fn returns_an_empty_map_for_an_empty_input_without_calling_the_provider() {
    let provider = provider(None);
    let done = upsert(&provider, &Rc::new(Store::default()), None, Vec::new());
    assert_eq!(done.unwrap(), "{}");
    assert!(provider.calls.borrow().is_empty());
}
