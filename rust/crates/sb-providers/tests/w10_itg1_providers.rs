//! `chain-served-model.test.ts`, `empty-response-retry.test.ts` and
//! `selection/newcomer-member.test.ts`. A `vi.fn()` provider is a `Scripted` one; a spied
//! `chat` or a stubbed global `fetch` is a stand-in `fetch` in `ProviderDeps`.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use common::Sync;
use common::chain::*;
use sb_contracts::agents::providers::provider_core_interface::{
    ProviderResponse, ProviderServedBy,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::{AppError, ErrorClass};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_providers::agents::providers::fallback_chain::{
    ChainAttemptMeta, FallbackChainOptions, FallbackChainProvider,
};
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_registry::*;
use sb_providers::agents::providers::selection::chain_model_failure::{
    install_model_benches, roster_benches,
};
use sb_providers::agents::providers::selection::model_roster::{ModelRoster, ModelRosterStore};
use sb_providers::common::cli_process::SyncResult;
use sb_rt::{Task, date_now, sleep};
use sb_sqlite::Db;

const SEAT: &str = "opencode";
const HOUR: f64 = 60.0 * 60.0 * 1000.0;

// ─── a stand-in `fetch` ──────────────────────────────────────────────────────

type Answer = dyn Fn(&str) -> (u16, String);

struct Http {
    answer: Box<Answer>,
    models: RefCell<Vec<String>>,
}

struct Once(RefCell<VecDeque<Vec<u8>>>);

fn settled<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

impl BodyStream for Once {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        settled(Ok(self.0.borrow_mut().pop_front()))
    }
    fn cancel(&self) -> Task<Result<(), Thrown>> {
        self.0.borrow_mut().clear();
        settled(Ok(()))
    }
}

impl Fetch for Http {
    fn fetch(&self, _url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let model = match &init.body {
            Some(sb_security::security::browser_security::FetchBody::Text(body)) => {
                json::parse(body)
                    .unwrap_or(Value::Null)
                    .get("model")
                    .and_then(Value::as_str)
                    .map(JsString::to_string_lossy)
                    .unwrap_or_default()
            }
            _ => String::new(),
        };
        let (status, answer) = (self.answer)(&model);
        self.models.borrow_mut().push(model);
        let stream = Rc::new(Once(RefCell::new(VecDeque::from([answer.into_bytes()]))));
        settled(Ok(Response::new(
            f64::from(status),
            json_headers(),
            Some(stream as Rc<dyn BodyStream>),
        )))
    }
}

fn json_headers() -> Headers {
    let mut headers = Headers::new();
    headers.push("content-type", "application/json");
    headers
}

fn http(answer: impl Fn(&str) -> (u16, String) + 'static) -> Rc<Http> {
    Rc::new(Http {
        answer: Box::new(answer),
        models: RefCell::default(),
    })
}

fn deps(http: &Rc<Http>, env: &[(&str, &str)]) -> ProviderDeps {
    ProviderDeps {
        http: http.clone(),
        env: [
            ("HOME", "/nonexistent-w10-itg1"),
            ("CODEX_HOME", "/nonexistent-w10-itg1"),
        ]
        .iter()
        .chain(env)
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect::<sb_log::runtime_paths::Env>()
        .into(),
        spawn_sync: Rc::new(Sync::returning(SyncResult {
            status: Some(0),
            stdout: Some("codex-cli 0.150.0\n".to_owned()),
            ..SyncResult::default()
        })),
    }
}

/// An invented key, put together so that no scanner takes it for one.
fn key(prefix: &str, tail: &str) -> ProviderCredential {
    ProviderCredential {
        api_key: Some([prefix, tail].concat()),
        ..ProviderCredential::default()
    }
}

async fn chat(provider: &FallbackChainProvider) -> Result<ProviderResponse, AppError> {
    provider
        .chat(&JsString::from("sys"), user("hi"), Vec::new(), None)
        .await
}

fn text(response: &ProviderResponse) -> String {
    response.text.to_string_lossy()
}

// ─── chain-served-model.test.ts ──────────────────────────────────────────────

#[test]
fn a_member_with_no_configured_model_names_the_model_it_runs() {
    for (seat, model) in [("claude", "claude-sonnet-5"), ("ollama", "llama3.3")] {
        world(move || async move {
            let answers = http(move |_| {
                let body = if seat == "claude" {
                    r#"{"id":"msg_1","type":"message","role":"assistant","model":"m","content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}"#
                } else {
                    r#"{"model":"m","message":{"role":"assistant","content":"ok"},"done":true,"prompt_eval_count":1,"eval_count":1}"#
                };
                (200, body.to_owned())
            });
            let health = health();
            let chain = build_provider_chain(
                &[seat.to_owned()],
                &[("claude".to_owned(), key("sk-ant-", "chain-served-model"))],
                ChainOverrides::default(),
                &deps(&answers, &[]),
                &health,
            )
            .unwrap();

            let response = chat(&chain).await.unwrap();

            assert_eq!(text(&response), "ok");
            assert_eq!(
                response.served_by,
                Some(ProviderServedBy {
                    provider: seat.to_owned(),
                    model: Some(model.to_owned()),
                })
            );
        });
    }
}

// ─── empty-response-retry.test.ts ────────────────────────────────────────────

fn plain(members: &[&Rc<Scripted>], health: &ProviderHealthRegistry) -> FallbackChainProvider {
    let providers = members
        .iter()
        .map(|p| Rc::clone(p) as Rc<dyn IAIProvider>)
        .collect();
    FallbackChainProvider::new(providers, FallbackChainOptions::default(), health).unwrap()
}

#[test]
fn asks_again_instead_of_declaring_every_provider_dead() {
    world(|| async {
        let health = health();
        let only = Scripted::new(
            "mock",
            vec![Act::text(""), Act::text("the answer on the second ask")],
        );
        let result = chat(&plain(&[&only], &health)).await.unwrap();
        assert_eq!(text(&result), "the answer on the second ask");
        assert_eq!(only.count(), 2);
    });
}

#[test]
fn gives_up_when_the_second_ask_is_empty_too() {
    world(|| async {
        let health = health();
        let only = Scripted::answering("mock", "");
        assert!(chat(&plain(&[&only], &health)).await.is_err());
        assert_eq!(only.count(), 2);
    });
}

#[test]
fn still_prefers_a_different_provider_over_asking_the_same_one_twice() {
    world(|| async {
        let health = health();
        let first = Scripted::answering("mock", "");
        let second = Scripted::answering("mock", "from the second provider");
        let result = chat(&plain(&[&first, &second], &health)).await.unwrap();
        assert_eq!(text(&result), "from the second provider");
    });
}

#[test]
fn does_not_retry_a_provider_that_threw_a_real_error() {
    world(|| async {
        let health = health();
        let only = Scripted::failing("mock", "API error 403: nope");
        assert!(chat(&plain(&[&only], &health)).await.is_err());
        assert_eq!(only.count(), 1);
    });
}

#[test]
fn counts_a_reasoning_only_answer_as_empty_and_falls_over_to_the_sibling() {
    for reasoning in [
        "<reasoning>\nlet me think about the schema {\"a\":1}\n</reasoning>\n\n",
        "<think>hmm</think>",
        "<think>still going when the budget ran out",
    ] {
        world(move || async move {
            let health = health();
            let thinker = Scripted::answering("mock", reasoning);
            let second = Scripted::answering("mock", "a real answer");
            let result = chat(&plain(&[&thinker, &second], &health)).await.unwrap();
            assert_eq!(text(&result), "a real answer");
            assert_eq!(second.count(), 1);
        });
    }
}

#[test]
fn keeps_an_answer_whose_visible_text_follows_the_reasoning() {
    world(|| async {
        let health = health();
        let thinker = Scripted::answering("mock", "<reasoning>\nplan\n</reasoning>\n\nthe answer");
        let second = Scripted::answering("mock", "unused");
        let result = chat(&plain(&[&thinker, &second], &health)).await.unwrap();
        assert!(text(&result).contains("the answer"));
        assert_eq!(second.count(), 0);
    });
}

// ─── selection/newcomer-member.test.ts ───────────────────────────────────────

struct Bench {
    roster: Rc<ModelRosterStore>,
    now: Rc<Cell<f64>>,
    stale: Rc<RefCell<Vec<String>>>,
    health: ProviderHealthRegistry,
    uninstall: Box<dyn Fn()>,
}

impl Bench {
    fn new() -> Self {
        let roster = Rc::new(ModelRosterStore::new(Db::spawn().unwrap(), ":memory:").unwrap());
        let now = Rc::new(Cell::new(date_now()));
        let stale = Rc::new(RefCell::new(Vec::new()));
        let (read_now, read_stale) = (now.clone(), stale.clone());
        let uninstall = install_model_benches(roster_benches(
            roster.clone(),
            Box::new(move || read_now.get()),
            Box::new(move |seat| {
                read_stale.borrow_mut().push(seat.to_owned());
                Ok(())
            }),
        ));
        Self {
            roster,
            now,
            stale,
            health: health(),
            uninstall,
        }
    }

    fn benched_until(&self, seat: &str, model: &str) -> Option<f64> {
        self.roster
            .benched_until(seat, model, self.now.get())
            .unwrap()
    }

    fn benched(&self) -> Option<f64> {
        self.benched_until(SEAT, "new-model")
    }

    fn advance(&self, ms: f64) {
        self.now.set(self.now.get() + ms);
    }

    /// A newcomer in front of the seat's configured model, on one seat.
    fn one_seat(
        &self,
        newcomer: &Rc<Scripted>,
        incumbent: &Rc<Scripted>,
        options: FallbackChainOptions,
    ) -> FallbackChainProvider {
        self.chain(
            &[newcomer, incumbent],
            vec![
                meta(SEAT, "new-model", true),
                meta(SEAT, "own-model", false),
            ],
            options,
        )
    }

    fn chain(
        &self,
        members: &[&Rc<Scripted>],
        attempt_meta: Vec<ChainAttemptMeta>,
        options: FallbackChainOptions,
    ) -> FallbackChainProvider {
        let providers = members
            .iter()
            .map(|p| Rc::clone(p) as Rc<dyn IAIProvider>)
            .collect();
        FallbackChainProvider::new(
            providers,
            FallbackChainOptions {
                attempt_meta,
                ..options
            },
            &self.health,
        )
        .unwrap()
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        (self.uninstall)();
    }
}

fn meta(provider: &str, model: &str, newcomer: bool) -> ChainAttemptMeta {
    ChainAttemptMeta {
        provider: provider.to_owned(),
        model: model.to_owned(),
        newcomer: newcomer.then_some(true),
    }
}

fn member(acts: Vec<Act>) -> Rc<Scripted> {
    Scripted::new(SEAT, acts)
}

fn answers(reply: &str) -> Rc<Scripted> {
    member(vec![Act::text(reply)])
}

fn fails(message: &str) -> Rc<Scripted> {
    member(vec![Act::fail(message)])
}

fn options() -> FallbackChainOptions {
    FallbackChainOptions::default()
}

#[test]
fn finishes_the_same_call_on_the_configured_model_after_a_newcomers_failure() {
    let quota = AppError {
        name: "QuotaExhaustedError".to_owned(),
        class: Some(ErrorClass::QuotaExhausted {
            retry_after_ms: 3.0 * HOUR,
        }),
        ..AppError::new("usage quota exhausted")
    };
    let cases = [
        (
            AppError::new("API error 403: usage quota exceeded"),
            45.0 * 60.0 * 1000.0,
        ),
        (
            AppError::new("API error 429: rate-limited"),
            45.0 * 60.0 * 1000.0,
        ),
        (
            AppError::new("FreeUsageLimitError: free usage limit reached"),
            45.0 * 60.0 * 1000.0,
        ),
        (quota, 3.0 * HOUR),
        (
            AppError::new("API error 403: this model is not available on your plan"),
            24.0 * HOUR,
        ),
        (
            AppError::new("API error 400: invalid schema for tool file_read"),
            24.0 * HOUR,
        ),
        (
            AppError::new("API error 404: model new-model does not exist"),
            7.0 * 24.0 * HOUR,
        ),
    ];
    for (error, bench_ms) in cases {
        world(move || async move {
            let bench = Bench::new();
            let newcomer = member(vec![Act::Fail(error.clone())]);
            let incumbent = answers("configured answer");

            let reply = chat(&bench.one_seat(&newcomer, &incumbent, options()))
                .await
                .unwrap();

            assert_eq!(text(&reply), "configured answer", "{}", error.message);
            assert_eq!(
                reply.served_by,
                Some(ProviderServedBy {
                    provider: SEAT.to_owned(),
                    model: Some("own-model".to_owned()),
                })
            );
            assert!(bench.health.is_available(SEAT));
            assert!(
                bench
                    .health
                    .get_entry(SEAT)
                    .is_none_or(|e| e.status() == "healthy"),
                "{}",
                error.message
            );
            assert_eq!(
                bench.benched(),
                Some(bench.now.get() + bench_ms),
                "{}",
                error.message
            );
            chat(&bench.one_seat(&newcomer, &incumbent, options()))
                .await
                .unwrap();
            assert_eq!(newcomer.count(), 1);
        });
    }
}

#[test]
fn has_its_list_read_again_only_when_the_model_is_not_served() {
    world(|| async {
        let bench = Bench::new();
        let limited = fails("API error 429: rate-limited");
        chat(&bench.one_seat(&limited, &answers("a"), options()))
            .await
            .unwrap();
        assert!(bench.stale.borrow().is_empty());
        bench.advance(2.0 * HOUR);
        let gone = fails("ModelError: model not supported");
        chat(&bench.one_seat(&gone, &answers("a"), options()))
            .await
            .unwrap();
        assert_eq!(*bench.stale.borrow(), [SEAT]);
    });
}

#[test]
fn has_the_list_read_again_when_the_seats_own_model_is_not_served_either() {
    world(|| async {
        let bench = Bench::new();
        let own = fails("API error 404: model own-model not found");
        let chain = bench.chain(&[&own], vec![meta(SEAT, "own-model", false)], options());
        for _ in 0..2 {
            assert!(
                chat(&chain)
                    .await
                    .unwrap_err()
                    .message
                    .contains("not found")
            );
        }
        assert_eq!(*bench.stale.borrow(), [SEAT]);
        bench.advance(HOUR);
        assert!(
            chat(&chain)
                .await
                .unwrap_err()
                .message
                .contains("not found")
        );
        assert_eq!(*bench.stale.borrow(), [SEAT, SEAT]);
    });
}

#[test]
fn is_benched_by_the_third_empty_or_broken_answer_in_a_row_not_the_first() {
    world(|| async {
        let bench = Bench::new();
        let broken = fails("API error 500: upstream");
        let chain = bench.one_seat(&broken, &answers("a"), options());
        chat(&chain).await.unwrap();
        chat(&chain).await.unwrap();
        assert_eq!(bench.benched(), None);
        chat(&chain).await.unwrap();
        assert_eq!(bench.benched(), Some(bench.now.get() + HOUR));
        bench.advance(HOUR + 1.0);
        chat(&chain).await.unwrap();
        assert_eq!(bench.benched(), Some(bench.now.get() + 2.0 * HOUR));
    });
}

#[test]
fn starts_its_strikes_over_once_it_answers() {
    world(|| async {
        let bench = Bench::new();
        let replies = member(vec![
            Act::fail("API error 500"),
            Act::fail("API error 500"),
            Act::text("fine"),
            Act::fail("API error 500"),
        ]);
        let chain = bench.one_seat(&replies, &answers("a"), options());
        for _ in 0..4 {
            chat(&chain).await.unwrap();
        }
        assert_eq!(bench.benched(), None);
    });
}

#[test]
fn neither_records_nor_clears_the_configured_models_failures() {
    world(|| async {
        let bench = Bench::new();
        bench.health.record_failure(SEAT, "earlier");
        let before = bench.health.get_entry(SEAT).unwrap();
        let heard = Rc::new(Cell::new(0));
        let (responsive, unresponsive) = (heard.clone(), heard.clone());
        let hooks = FallbackChainOptions {
            on_model_responsive: Some(Rc::new(move |_, _| responsive.set(responsive.get() + 1))),
            on_model_unresponsive: Some(Rc::new(move |_, _| {
                unresponsive.set(unresponsive.get() + 1);
                Ok(())
            })),
            ..options()
        };

        chat(&bench.one_seat(&answers("new"), &answers("a"), hooks))
            .await
            .unwrap();

        let after = bench.health.get_entry(SEAT).unwrap();
        assert_eq!(after.consecutive_failures(), before.consecutive_failures());
        assert_eq!(after.status(), before.status());
        assert_eq!(heard.get(), 0);
    });
}

#[test]
fn never_counts_toward_demoting_the_global_default_when_it_stays_silent() {
    world(|| async {
        let bench = Bench::new();
        let heard = Rc::new(Cell::new(0));
        let count = heard.clone();
        let silent = member(vec![Act::Hang]);
        let chain = bench.one_seat(
            &silent,
            &answers("a"),
            FallbackChainOptions {
                on_model_unresponsive: Some(Rc::new(move |_, _| {
                    count.set(count.get() + 1);
                    Ok(())
                })),
                attempt_timeout_ms: Some(5.0),
                ..options()
            },
        );
        chat(&chain).await.unwrap();
        assert_eq!(heard.get(), 0);
    });
}

#[test]
fn neither_applies_nor_changes_thinking_suppression() {
    world(|| async {
        let bench = Bench::new();
        bench.health.disable_thinking(SEAT);
        let newcomer = answers("new");
        newcomer.disable_thinking.set(Some(false));
        for _ in 0..3 {
            chat(&bench.one_seat(&newcomer, &answers("a"), options()))
                .await
                .unwrap();
        }
        assert_eq!(newcomer.disable_thinking.get(), Some(false));
        assert!(bench.health.is_thinking_disabled(SEAT));
    });
}

#[test]
fn tells_whoever_holds_the_pick_for_itself_and_for_a_configured_member() {
    world(|| async {
        let bench = Bench::new();
        let failures = Rc::new(RefCell::new(Vec::new()));
        let heard = failures.clone();
        let down = fails("API error 500: upstream");
        let chain = bench.one_seat(
            &down,
            &fails("API error 500: upstream"),
            FallbackChainOptions {
                on_member_failure: Some(Rc::new(move |seat: &str, model: &str| {
                    heard.borrow_mut().push((seat.to_owned(), model.to_owned()));
                })),
                ..options()
            },
        );
        let _ = chat(&chain).await;
        assert_eq!(
            *failures.borrow(),
            [
                (SEAT.to_owned(), "new-model".to_owned()),
                (SEAT.to_owned(), "own-model".to_owned()),
            ]
        );
    });
}

async fn recovering(bench: &Bench) {
    bench.health.record_overloaded_short(SEAT, "API error 503");
    sleep(HOUR).await;
    assert!(bench.health.is_recovering(SEAT));
}

#[test]
fn a_recovering_seats_newcomer_is_asked_only_after_the_configured_model_answered_the_probe() {
    world(|| async {
        let bench = Bench::new();
        recovering(&bench).await;
        let newcomer = answers("new");
        let incumbent = answers("probe ok");
        let reply = chat(&bench.one_seat(&newcomer, &incumbent, options()))
            .await
            .unwrap();
        assert_eq!(text(&reply), "new");
        assert_eq!((incumbent.count(), newcomer.count()), (1, 1));
    });
}

#[test]
fn a_recovering_seats_newcomer_is_not_asked_when_the_probe_fails() {
    world(|| async {
        let bench = Bench::new();
        recovering(&bench).await;
        let newcomer = answers("new");
        let down = fails("API error 503");
        assert!(
            chat(&bench.one_seat(&newcomer, &down, options()))
                .await
                .is_err()
        );
        assert_eq!(newcomer.count(), 0);
    });
}

#[test]
fn a_recovering_seats_newcomer_is_not_asked_with_no_configured_model_of_that_seat() {
    world(|| async {
        let bench = Bench::new();
        recovering(&bench).await;
        let newcomer = answers("new");
        let other = Scripted::answering("deepseek", "other seat");
        let chain = bench.chain(
            &[&newcomer, &other],
            vec![meta(SEAT, "new-model", true), meta("deepseek", "d", false)],
            options(),
        );
        assert_eq!(text(&chat(&chain).await.unwrap()), "other seat");
        assert_eq!(newcomer.count(), 0);
    });
}

fn chat_member(seat: &str, model: &str, newcomer: bool, listed: bool) -> ChainMember {
    ChainMember {
        seat: seat.to_owned(),
        model: Some(model.to_owned()),
        newcomer: newcomer.then_some(true),
        account_listed_model: listed.then_some(true),
    }
}

#[test]
fn sends_a_subscriptions_picked_model_only_for_the_member_picked_from_its_list() {
    world(|| async {
        let bench = Bench::new();
        let asked = http(|_| (400, "refused".to_owned()));
        let subscription = ProviderCredential {
            openai_auth_mode: Some(
                sb_config::config::config_types::types::providers::OpenAiAuthMode::ChatgptSubscription,
            ),
            openai_subscription_access_token: Some(["sk-", "test-subscription"].concat()),
            openai_subscription_account_id: Some("account".to_owned()),
            ..ProviderCredential::default()
        };
        let chain = build_provider_chain(
            &[],
            &[("openai".to_owned(), subscription)],
            ChainOverrides {
                members: Some(vec![
                    chat_member("openai", "gpt-listed", true, true),
                    chat_member("openai", "gpt-own", false, false),
                ]),
                ..ChainOverrides::default()
            },
            &deps(&asked, &[("OPENAI_MODEL", "gpt-pinned")]),
            &bench.health,
        )
        .unwrap();

        let _ = chat(&chain).await;

        assert_eq!(*asked.models.borrow(), ["gpt-listed", "gpt-pinned"]);
    });
}

#[test]
fn asks_one_seat_for_two_models_and_a_refused_newcomer_leaves_the_call_to_the_configured_one() {
    world(|| async {
        let bench = Bench::new();
        let asked = http(|model| {
            if model == "new-model" {
                (
                    403,
                    r#"{"error":{"message":"usage quota exceeded"}}"#.to_owned(),
                )
            } else {
                (200, r#"{"choices":[{"message":{"content":"hi"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1}}"#.to_owned())
            }
        });
        let chain = build_provider_chain(
            &[],
            &[("deepseek".to_owned(), key("sk-", "test-newcomer"))],
            ChainOverrides {
                members: Some(vec![
                    chat_member("deepseek", "new-model", true, false),
                    chat_member("deepseek", "own-model", false, false),
                ]),
                ..ChainOverrides::default()
            },
            &deps(&asked, &[]),
            &bench.health,
        )
        .unwrap();

        let reply = chat(&chain).await.unwrap();

        assert_eq!(text(&reply), "hi");
        assert_eq!(*asked.models.borrow(), ["new-model", "own-model"]);
        assert!(bench.benched_until("deepseek", "new-model").is_some());
        assert!(bench.health.is_available("deepseek"));
    });
}
