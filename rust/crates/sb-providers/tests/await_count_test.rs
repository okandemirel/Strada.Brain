//! How many microtasks pass before each call answers, counted against a chain of bare `await`s.
//! The expected numbers were counted the same way on the original under Node 26.15.0.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::Cell;
use std::rc::Rc;

use common::{Reply, isolated, jwt};
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_providers::agents::providers::selection::served_list::load_served_lists;
use sb_providers::common::openai_subscription_auth::*;
use sb_replay::TempDir;
use sb_rt::{Task, start, yield_now};

/// Microtasks between a call just made and its answer.
async fn ticks<T: Clone + 'static>(called: Task<T>) -> usize {
    let answered = Rc::new(Cell::new(None));
    let count = Rc::new(Cell::new(0));
    let (at, n) = (answered.clone(), count.clone());
    start(async move {
        called.await;
        at.set(Some(n.get()));
    });
    loop {
        if let Some(at) = answered.get() {
            return at;
        }
        assert!(count.get() < 50, "no answer");
        yield_now().await;
        count.set(count.get() + 1);
    }
}

struct Unreachable;

impl Fetch for Unreachable {
    fn fetch(&self, _: FetchRequest) -> Task<Result<Rc<dyn FetchResponse>, AppError>> {
        let task = Task::pending();
        task.settle(Err(AppError::new("x")));
        task
    }
}

struct Lists(bool);

#[async_trait::async_trait(?Send)]
impl IAIProvider for Lists {
    fn name(&self) -> String {
        "seat".to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }
    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        unreachable!("a list is all that is asked")
    }
    fn list_served_models(&self) -> Option<LocalFuture<'_, Result<Vec<ServedModel>, AppError>>> {
        let model = ServedModel {
            id: "m".to_owned(),
            r#type: None,
            created_at: None,
            context_window: None,
            max_output: None,
            status: None,
        };
        self.0
            .then(|| Box::pin(async { Ok(vec![model]) }) as LocalFuture<'_, _>)
    }
}

fn with_old_token(dir: &TempDir) {
    let old = jwt(-900, "");
    let text =
        format!(r#"{{"tokens":{{"access_token":"{old}","account_id":"a","refresh_token":"r"}}}}"#);
    std::fs::write(dir.join("auth.json"), text).unwrap();
}

const GOOD: fn() -> Rc<dyn Fetch> = || {
    let token = jwt(3600, "");
    Reply::new(true, 200.0, &format!(r#"{{"access_token":"{token}"}}"#))
};
const REFUSED: fn() -> Rc<dyn Fetch> = || Reply::new(false, 400.0, "{}");
const NULL: fn() -> Rc<dyn Fetch> = || Reply::new(true, 200.0, "null");

#[test]
fn a_refresh_and_an_inspection_answer_after_as_many_microtasks_as_the_original() {
    isolated(|| async {
        let dir = TempDir::new().unwrap();
        let refresh_of = |name: &str, fetch| {
            refresh_open_ai_subscription_token(RefreshOptions {
                auth_file: Some(dir.join(name)),
                env: None,
                fetch,
                now_ms: None,
            })
        };
        let refresh = |fetch| refresh_of("auth.json", fetch);
        let ensure = |fetch| {
            let options = InspectOpenAiSubscriptionAuthOptions {
                auth_file: Some(dir.join("auth.json")),
                ..Default::default()
            };
            start(ensure_open_ai_subscription_auth(options, fetch))
        };

        assert_eq!(ticks(refresh_of("none.json", GOOD())).await, 3, "no file");
        with_old_token(&dir);
        assert_eq!(ticks(refresh(REFUSED())).await, 4, "refused");
        assert_eq!(ticks(refresh(Rc::new(Unreachable))).await, 4, "no answer");
        assert_eq!(ticks(refresh(NULL())).await, 5, "a null reply throws");
        assert_eq!(ticks(refresh(GOOD())).await, 5, "renewed");
        assert_eq!(ticks(ensure(GOOD())).await, 0, "nothing to renew");
        with_old_token(&dir);
        assert_eq!(ticks(ensure(REFUSED())).await, 5, "inspected, refused");
        assert_eq!(ticks(ensure(GOOD())).await, 6, "inspected, renewed");
        with_old_token(&dir);
        let _first = ensure(GOOD());
        assert_eq!(ticks(refresh(NULL())).await, 5, "the refresh under way");
        std::fs::write(dir.join("auth.json"), "null").unwrap();
        assert_eq!(ticks(refresh(GOOD())).await, 3, "a null file throws");
    });
}

#[test]
fn served_lists_answer_after_as_many_microtasks_as_the_original() {
    isolated(|| async {
        let load = |seats: &[&str], provider: Option<Rc<dyn IAIProvider>>| {
            let seats: Vec<String> = seats.iter().map(|s| (*s).to_owned()).collect();
            let provider_for = Rc::new(move |_: &str| Ok(provider.clone()));
            start(async move { load_served_lists(&seats, provider_for, |_| true).await })
        };
        assert_eq!(ticks(load(&[], None)).await, 1, "no seat");
        assert_eq!(ticks(load(&["a"], None)).await, 2, "no provider");
        assert_eq!(ticks(load(&["a"], Some(Rc::new(Lists(false))))).await, 2);
        assert_eq!(
            ticks(load(&["a", "b"], Some(Rc::new(Lists(true))))).await,
            3
        );
    });
}
