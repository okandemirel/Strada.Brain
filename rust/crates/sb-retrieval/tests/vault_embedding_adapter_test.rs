//! `src/vault/embedding-adapter.test.ts`.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_retrieval::vault::embedding_adapter::{
    EmbeddingAdapter, EmbeddingProvider, VectorHit, VectorStore,
};

#[derive(Clone, Copy)]
enum Embed {
    /// One vector for each text.
    Works,
    Throws,
    Nothing,
}

struct Provider(Embed);

impl EmbeddingProvider for Provider {
    fn model(&self) -> String {
        "fake".to_owned()
    }

    fn dim(&self) -> f64 {
        3.0
    }

    fn embed(&self, texts: Vec<JsString>) -> LocalFuture<'static, Result<Vec<Vec<f32>>, AppError>> {
        let how = self.0;
        Box::pin(async move {
            match how {
                Embed::Works => Ok(texts.iter().map(|_| vec![0.1, 0.2, 0.3]).collect()),
                Embed::Throws => Err(AppError::new("provider down")),
                Embed::Nothing => Ok(Vec::new()),
            }
        })
    }
}

#[derive(Default)]
struct Store {
    semantic: Option<bool>,
    next: Cell<f64>,
    items: RefCell<Vec<(f64, Value)>>,
    search_calls: Cell<usize>,
}

impl VectorStore for Store {
    fn add(&self, _: Vec<f32>, payload: Value) -> Result<f64, AppError> {
        self.next.set(self.next.get() + 1.0);
        self.items.borrow_mut().push((self.next.get(), payload));
        Ok(self.next.get())
    }

    fn remove(&self, id: f64) -> Result<(), AppError> {
        self.items.borrow_mut().retain(|(at, _)| *at != id);
        Ok(())
    }

    fn search(&self, _: Vec<f32>, k: f64) -> Result<Vec<VectorHit>, AppError> {
        self.search_calls.set(self.search_calls.get() + 1);
        Ok(self
            .items
            .borrow()
            .iter()
            .take(k as usize)
            .map(|(id, payload)| VectorHit {
                id: *id,
                score: 1.0,
                payload: Some(payload.clone()),
            })
            .collect())
    }

    fn clear(&self) -> Result<(), AppError> {
        self.items.borrow_mut().clear();
        self.next.set(0.0);
        Ok(())
    }

    fn semantic(&self) -> Option<bool> {
        self.semantic
    }
}

fn store(semantic: Option<bool>) -> Rc<Store> {
    Rc::new(Store {
        semantic,
        ..Store::default()
    })
}

fn adapter(embed: Embed, store: Rc<Store>) -> EmbeddingAdapter {
    EmbeddingAdapter::new(Rc::new(Provider(embed)), store, None)
}

#[test]
fn is_not_semantic_when_the_store_omits_the_flag() {
    assert!(!adapter(Embed::Works, store(None)).is_semantic());
}

#[test]
fn is_not_semantic_when_the_store_says_false() {
    assert!(!adapter(Embed::Works, store(Some(false))).is_semantic());
}

#[test]
fn is_semantic_only_when_the_store_says_true() {
    assert!(adapter(Embed::Works, store(Some(true))).is_semantic());
}

fn finds_nothing_and_never_searches(embed: Embed) {
    sb_rt::run(async move {
        let store = store(Some(true));
        let adapter = adapter(embed, store.clone());
        let out = adapter.search(&JsString::from("query"), 5.0).await;
        assert_eq!(out, Vec::<VectorHit>::new());
        // The provider gave nothing before the store was consulted.
        assert_eq!(store.search_calls.get(), 0);
    })
    .unwrap();
}

#[test]
fn search_returns_nothing_when_the_provider_throws() {
    finds_nothing_and_never_searches(Embed::Throws);
}

#[test]
fn search_returns_nothing_when_the_provider_yields_no_vector() {
    finds_nothing_and_never_searches(Embed::Nothing);
}

#[test]
fn search_delegates_to_the_store() {
    sb_rt::run(async {
        let store = store(Some(true));
        let adapter = adapter(Embed::Works, store.clone());
        let mut payload = Object::new();
        payload.insert("chunkId", "c1");
        adapter
            .store
            .add(vec![0.1, 0.2, 0.3], Value::Object(payload.clone()))
            .unwrap();

        let out = adapter.search(&JsString::from("query"), 5.0).await;
        assert_eq!(store.search_calls.get(), 1);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].payload, Some(Value::Object(payload)));
    })
    .unwrap();
}
