//! The node verifier cases of `src/agents/providers/claude-seat-review.test.ts`: the real
//! verifier over the real `ProviderManager` and registry; only the network is a stand-in. The
//! original's stand-in seats do not stream, so the verifier is told not to.
#![allow(clippy::unwrap_used, clippy::float_cmp)]

mod sup1_support;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use sb_contracts::supervisor::supervisor_types::NodeResult;
use sb_goals::supervisor::supervisor_types::{Unanswered, Verdict, VerificationVerdict};
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_orchestrate::supervisor::supervisor_verification::{
    NodeVerifier, create_supervisor_node_verifier,
};
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_manager::{
    ProviderManager, ProviderManagerDeps, ProviderManagerOptions,
};
use sb_providers::agents::providers::provider_registry::ProviderCredential;
use sb_providers::common::cli_process::{SpawnSync, SyncOptions, SyncResult};
use sb_replay::TempDir;
use sb_rt::{Task, date_now};
use sup1_support::admission::Fixed;
use sup1_support::verifier::{chat_context, health, worker_node};
use sup1_support::*;

const APPROVES: &str = r#"{"verdict":"approve","approved":true,"reasoning":"looks right"}"#;

/// What a seat does at call time: the status and the text it answers.
type Behaviour = Box<dyn Fn(&str) -> (u16, &'static str)>;

struct Network {
    behaviour: Behaviour,
    /// The seat of every request.
    served: RefCell<Vec<String>>,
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

impl Fetch for Network {
    fn fetch(&self, url: &str, _: RequestInit) -> Task<Result<Response, Thrown>> {
        let claude = url.contains("anthropic");
        let seat = if claude { "claude" } else { "openai" };
        assert!(
            claude || url.contains("openai"),
            "an unexpected host: {url}"
        );
        self.served.borrow_mut().push(seat.to_string());
        let (status, text) = (self.behaviour)(seat);
        let text = text.replace('"', "\\\"");
        let body = if claude {
            format!(
                r#"{{"id":"m","type":"message","role":"assistant","model":"invented-model","content":[{{"type":"text","text":"{text}"}}],"stop_reason":"end_turn","usage":{{"input_tokens":10,"output_tokens":5}}}}"#
            )
        } else {
            format!(
                r#"{{"choices":[{{"index":0,"message":{{"role":"assistant","content":"{text}"}},"finish_reason":"stop"}}],"usage":{{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}}}}"#
            )
        };
        let stream = Rc::new(Once(RefCell::new(VecDeque::from([body.into_bytes()]))));
        settled(Ok(Response::new(
            f64::from(status),
            Headers::new(),
            Some(stream as Rc<dyn BodyStream>),
        )))
    }
}

struct NoProcess;

impl SpawnSync for NoProcess {
    fn spawn_sync(
        &self,
        _: &str,
        _: &[&str],
        _: SyncOptions,
    ) -> Result<SyncResult, sb_contracts::AppError> {
        Err(sb_contracts::AppError::new("the tests start no process"))
    }
}

struct Seats {
    _preferences: TempDir,
    network: Rc<Network>,
    health: ProviderHealthRegistry,
    verify: NodeVerifier,
}

impl Seats {
    fn served_by(&self, seat: &str) -> usize {
        let served = self.network.served.borrow();
        served.iter().filter(|s| *s == seat).count()
    }

    async fn verify(&self, provider: &str) -> VerificationVerdict {
        let node = NodeResult {
            provider: provider.to_string(),
            model: "invented-model".to_string(),
            cost: 0.0,
            artifacts: Vec::new(),
            ..worker_node()
        };
        let mut context = chat_context();
        context.envelope.chat_id = "chat:web:1".to_string();
        (self.verify)(node, context).await.unwrap()
    }

    fn bench(&self, seat: &str, since: f64) -> f64 {
        self.health.get_entry(seat).unwrap().cooldown_until() - since
    }
}

/// Production credentials carry the Claude seat under both keys.
const BOTH_KEYS: &[&str] = &["claude", "anthropic", "openai"];

/// `manager(chain, strict)` with its own health registry.
fn seats(
    chain: &[&str],
    strict: bool,
    behaviour: impl Fn(&str) -> (u16, &'static str) + 'static,
) -> Seats {
    seats_keyed(BOTH_KEYS, chain, strict, behaviour)
}

fn seats_keyed(
    keys: &[&str],
    chain: &[&str],
    strict: bool,
    behaviour: impl Fn(&str) -> (u16, &'static str) + 'static,
) -> Seats {
    let network = Rc::new(Network {
        behaviour: Box::new(behaviour),
        served: RefCell::default(),
    });
    let health = health();
    let keyed = |name: &&str| {
        let credential = ProviderCredential {
            api_key: Some(format!("invented-{name}-key")),
            ..ProviderCredential::default()
        };
        ((*name).to_string(), credential)
    };
    // One preference database per manager: the tests run side by side.
    let preferences = TempDir::new().unwrap();
    let manager = ProviderManager::new(
        ProviderManagerOptions {
            default_provider: Fixed::new("chain", false, APPROVES, (10.0, 5.0)),
            credentials: keys.iter().map(keyed).collect(),
            model_overrides: None,
            preferences_db_path: Some(preferences.path()),
            default_provider_order: chain.iter().map(|n| (*n).to_string()).collect(),
            ollama_base_url: None,
            base_url_overrides: None,
            provider_response_timeout_ms: None,
            chain_is_exhaustive: strict,
        },
        ProviderManagerDeps {
            db: sb_sqlite::Db::spawn().unwrap(),
            providers: ProviderDeps {
                http: network.clone(),
                env: Default::default(),
                spawn_sync: Rc::new(NoProcess),
            },
            health: health.clone(),
        },
    )
    .unwrap();
    let verify = create_supervisor_node_verifier(manager, health.clone(), Some(false));
    Seats {
        _preferences: preferences,
        network,
        health,
        verify,
    }
}

fn up(_: &str) -> (u16, &'static str) {
    (200, APPROVES)
}

#[test]
fn provider_chain_anthropic_strict_a_node_is_reviewed_by_its_own_seat_and_says_so() {
    run(async {
        for spelling in ["claude", "anthropic"] {
            let verdict = seats(&["anthropic"], true, up).verify(spelling).await;
            assert_eq!(verdict.independent, Some(false), "{spelling}");
            assert!(verdict.verifier_provider.contains("same provider"));
        }
    });
}

#[test]
fn provider_chain_anthropic_openai_a_node_is_verified_by_openai() {
    run(async {
        for (spelling, strict) in [
            ("claude", true),
            ("anthropic", true),
            ("claude", false),
            ("anthropic", false),
        ] {
            let s = seats(&["anthropic", "openai"], strict, up);
            let verdict = s.verify(spelling).await;
            assert_eq!(verdict.verifier_provider, "openai", "{spelling} {strict}");
            assert_eq!(verdict.verdict, Verdict::Approve);
            assert_eq!(verdict.independent, None);
        }
    });
}

#[test]
fn a_verifier_that_fails_at_call_time_is_benched_so_the_next_node_is_not_sent_to_it() {
    run(async {
        let s = seats(&["anthropic", "openai"], true, |seat| {
            if seat == "openai" {
                (503, "service unavailable")
            } else {
                up(seat)
            }
        });
        let first = s.verify("claude").await;
        let asked = s.served_by("openai");
        s.verify("claude").await;
        assert_eq!(first.verdict, Verdict::Skipped);
        assert_eq!(first.unanswered, Some(Unanswered::Threw));
        assert_eq!(first.verifier_provider, "openai");
        // One call: the network counts its retries, and the next node adds none.
        assert!(asked > 0);
        assert_eq!(s.served_by("openai"), asked);
        assert!(!s.health.is_available("openai"));
    });
}

#[test]
fn a_verifier_that_answers_with_nothing_is_benched_after_repeated_empties_as_a_chain_benches_its_member()
 {
    run(async {
        let s = seats(&["anthropic", "openai"], true, |seat| {
            (200, if seat == "openai" { "" } else { APPROVES })
        });
        let mut verdicts = Vec::new();
        for _ in 0..3 {
            verdicts.push(s.verify("claude").await);
        }
        assert_eq!(verdicts[0].verdict, Verdict::Skipped);
        assert_eq!(verdicts[0].unanswered, Some(Unanswered::Empty));
        assert_eq!(verdicts[0].verifier_provider, "openai");
        assert_eq!(s.served_by("openai"), 2);
        assert!(!s.health.is_available("openai"));
    });
}

#[test]
fn an_independent_verifiers_503_earns_the_chains_bench_the_only_seat_reviewing_itself_keeps_the_short_one()
 {
    run(async {
        let down = |_: &str| (503, "service unavailable");
        let before = date_now();
        let both = seats(&["anthropic", "openai"], true, down);
        both.verify("claude").await;
        let independent_bench = both.bench("openai", before);
        let alone = seats(&["anthropic"], true, down);
        let lone = alone.verify("claude").await;
        assert!(independent_bench >= 5.0 * 60_000.0, "{independent_bench}");
        assert_eq!(lone.independent, Some(false));
        // A seat with nobody beside it gets the 30s single-provider bench (guard).
        assert!(alone.bench("claude", before) <= 60_000.0);
    });
}

#[test]
fn an_openai_node_on_the_same_chain_is_verified_by_the_claude_seat() {
    run(async {
        let verdict = seats(&["anthropic", "openai"], true, up)
            .verify("openai")
            .await;
        let seat = sb_providers::agents::providers::provider_identity::provider_record_key(
            &verdict.verifier_provider,
        );
        assert_eq!(seat, "claude");
        assert_eq!(verdict.independent, None);
    });
}

/// A Claude seat keyed only as `anthropic` is listed but cannot be built bare as `claude`.
#[test]
fn the_workers_own_seat_that_cannot_be_built_bare_does_not_review_under_its_name() {
    run(async {
        let s = seats_keyed(&["anthropic", "openai"], &["anthropic", "openai"], true, up);
        s.health
            .record_credential_rejected("openai", "401 invalid key", None)
            .unwrap();
        let verdict = s.verify("claude").await;
        assert!(s.network.served.borrow().is_empty());
        assert_eq!(verdict.verdict, Verdict::Skipped);
        assert_eq!(verdict.unanswered, Some(Unanswered::NoHealthyVerifier));
    });
}
