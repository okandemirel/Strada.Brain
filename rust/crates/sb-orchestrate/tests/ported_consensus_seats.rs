//! The consensus-review cases of `src/agents/providers/claude-seat-review.test.ts`: the real
//! reviewer choice and consensus flow over the real `ProviderManager`, health registry and
//! consensus manager; only the network is a stand-in.
//!
//! Where the original mocks a seat that cannot be built, the real manager can list but not build
//! only the Claude seat keyed as `anthropic` alone; those two cases use it.
#![allow(clippy::unwrap_used, clippy::float_cmp)]

mod sup1_support;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use sb_config::config::config_types::ConsensusMode;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionRole, OriginalOutput, TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::tasks::types::TaskUsageEvent;
use sb_kernel::agent_core::routing::consensus_manager::{
    ConsensusConfig, ConsensusManager, DEFAULT_CONSENSUS_CONFIG,
};
use sb_kernel::agent_core::routing::task_classifier::TaskClassifier;
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_identity::provider_record_key;
use sb_providers::agents::providers::provider_manager::{
    ProviderManager, ProviderManagerDeps, ProviderManagerOptions,
};
use sb_providers::agents::providers::provider_registry::ProviderCredential;
use sb_providers::common::cli_process::{SpawnSync, SyncOptions, SyncResult};
use sb_replay::TempDir;
use sb_rt::{Task, date_now};
use sb_turn::agents::orchestrator_consensus::{
    ConsensusOutcomeCall, ConsensusVerdict, ConsensusVerificationParams, run_consensus_verification,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::consensus::resolve_consensus_review_assignment;
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::{
    SupervisorAssignment, SupervisorRoutingContext,
};
use sup1_support::admission::Fixed;
use sup1_support::verifier::health;
use sup1_support::*;

const APPROVES: &str = r#"{"verdict":"approve","approved":true,"reasoning":"looks right"}"#;

/// What a seat does with a request.
#[derive(Clone, Copy)]
enum Act {
    Answers(&'static str),
    /// An HTTP status and the error message in its body.
    Fails(u16, &'static str),
    /// Answers only the caller's abort.
    Stalls,
}

type Behaviour = Box<dyn Fn(&str) -> Act>;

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

fn answer(status: u16, body: String) -> Task<Result<Response, Thrown>> {
    let stream = Rc::new(Once(RefCell::new(VecDeque::from([body.into_bytes()]))));
    settled(Ok(Response::new(
        f64::from(status),
        Headers::from_init(&[("content-type".to_owned(), "application/json".to_owned())]).unwrap(),
        Some(stream as Rc<dyn BodyStream>),
    )))
}

impl Fetch for Network {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let seat = ["anthropic", "deepseek", "openai"]
            .into_iter()
            .find(|seat| url.contains(seat))
            .unwrap_or_else(|| panic!("an unexpected host: {url}"));
        let seat = if seat == "anthropic" { "claude" } else { seat };
        self.served.borrow_mut().push(seat.to_string());
        match (self.behaviour)(seat) {
            Act::Stalls => {
                let pending: Task<Result<Response, Thrown>> = Task::pending();
                let signal = init.signal.expect("a stalled request with no signal");
                let rejected = pending.clone();
                signal.add_listener(move |reason| {
                    rejected.settle(Err(Thrown::from_reason(reason)));
                    Ok(())
                });
                pending
            }
            Act::Fails(status, message) => {
                answer(status, format!(r#"{{"error":{{"message":"{message}"}}}}"#))
            }
            Act::Answers(text) => {
                let text = text.replace('"', "\\\"");
                let body = if seat == "claude" {
                    format!(
                        r#"{{"id":"m","type":"message","role":"assistant","model":"invented-model","content":[{{"type":"text","text":"{text}"}}],"stop_reason":"end_turn","usage":{{"input_tokens":10,"output_tokens":5}}}}"#
                    )
                } else {
                    format!(
                        r#"{{"choices":[{{"index":0,"message":{{"role":"assistant","content":"{text}"}},"finish_reason":"stop"}}],"usage":{{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}}}}"#
                    )
                };
                answer(200, body)
            }
        }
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
    manager: Rc<ProviderManager>,
}

/// Production credentials carry the Claude seat under both keys.
const BOTH_KEYS: &[&str] = &["claude", "anthropic", "openai"];

fn seats(chain: &[&str], strict: bool, behaviour: impl Fn(&str) -> Act + 'static) -> Seats {
    seats_keyed(BOTH_KEYS, chain, strict, behaviour)
}

fn seats_keyed(
    keys: &[&str],
    chain: &[&str],
    strict: bool,
    behaviour: impl Fn(&str) -> Act + 'static,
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
    Seats {
        _preferences: preferences,
        network,
        health,
        manager,
    }
}

fn up(_: &str) -> Act {
    Act::Answers(APPROVES)
}

fn openai_fails(status: u16, message: &'static str) -> impl Fn(&str) -> Act {
    move |seat| {
        if seat == "openai" {
            Act::Fails(status, message)
        } else {
            up(seat)
        }
    }
}

fn openai_says(text: &'static str) -> impl Fn(&str) -> Act {
    move |seat| {
        if seat == "openai" {
            Act::Answers(text)
        } else {
            up(seat)
        }
    }
}

/// What one run of the consensus flow told.
struct Checked {
    verdict: Option<ConsensusVerdict>,
    outcomes: Vec<(String, &'static str)>,
    usages: Vec<TaskUsageEvent>,
}

impl Seats {
    fn context(&self) -> SupervisorRoutingContext {
        SupervisorRoutingContext {
            provider_manager: self.manager.clone(),
            provider_router: None,
            model_intelligence: None,
            metrics: None,
            rate_limiter: None,
            task_classifier: Rc::new(TaskClassifier),
            health: self.health.clone(),
        }
    }

    fn assignment(
        &self,
        role: ExecutionRole,
        name: &str,
        provider: Rc<dyn IAIProvider>,
        reason: &str,
    ) -> SupervisorAssignment {
        SupervisorAssignment {
            role,
            provider_name: name.to_owned(),
            model_id: None,
            provider,
            reason: reason.to_owned(),
            trace_source: None,
            assignment_version: None,
            catalog_version: None,
            served_by: None,
            substitution: None,
        }
    }

    /// The executor the router picks: its pool is `listExecutionCandidates`.
    fn executor(&self) -> SupervisorAssignment {
        let candidates = self
            .manager
            .list_execution_candidates(Some("chat:web:1"))
            .unwrap();
        let name = candidates[0].name.clone();
        let provider = Fixed::new(&name, false, APPROVES, (1.0, 1.0));
        self.assignment(ExecutionRole::Executor, &name, provider, "routed")
    }

    fn resolve(
        &self,
        preferred: &SupervisorAssignment,
        current: &SupervisorAssignment,
    ) -> Option<SupervisorAssignment> {
        resolve_consensus_review_assignment(&self.context(), preferred, current, "chat:web:1")
            .unwrap()
    }

    fn alternate(&self, executor: &SupervisorAssignment) -> Option<SupervisorAssignment> {
        self.resolve(executor, executor)
    }

    async fn consensus(
        &self,
        executor: &SupervisorAssignment,
        reviewer: Option<SupervisorAssignment>,
        review_timeout_ms: f64,
    ) -> Checked {
        let outcomes: Rc<RefCell<Vec<(String, &'static str)>>> = Rc::default();
        let usages: Rc<RefCell<Vec<TaskUsageEvent>>> = Rc::default();
        let (noted, used) = (outcomes.clone(), usages.clone());
        let config = ConsensusConfig {
            mode: ConsensusMode::Always,
            review_timeout_ms,
            ..DEFAULT_CONSENSUS_CONFIG
        };
        let manager = ConsensusManager::new(config, self.health.clone()).unwrap();
        let verdict = run_consensus_verification(ConsensusVerificationParams {
            consensus_manager: Rc::new(manager),
            available_provider_count: 2.0,
            task_class: TaskClassification {
                r#type: TaskType::CodeGeneration,
                complexity: TaskComplexity::Simple,
                criticality: TaskCriticality::Critical,
            },
            confidence: 0.9,
            original_output: OriginalOutput {
                text: Some(js("Implemented the endpoint.")),
                tool_calls: None,
            },
            original_provider_name: executor.provider_name.clone(),
            prompt: js("Add the endpoint"),
            review_assignment: reviewer,
            chat_id: None,
            identity_key: "chat:web:1".to_owned(),
            log_label: None,
            on_usage: Some(Rc::new(move |usage| {
                used.borrow_mut().push(usage);
                Ok(())
            })),
            record_execution_trace: Rc::new(|_| {}),
            record_phase_outcome: Rc::new(move |call: ConsensusOutcomeCall<'_>| {
                noted
                    .borrow_mut()
                    .push((call.assignment.provider_name.clone(), call.status.as_str()));
            }),
        })
        .await
        .unwrap();
        Checked {
            verdict,
            outcomes: outcomes.take(),
            usages: usages.take(),
        }
    }

    fn served(&self) -> Vec<String> {
        self.network.served.borrow().clone()
    }

    /// Whether any request reached the seat of `executor`.
    fn reached(&self, executor: &SupervisorAssignment) -> bool {
        let seat = provider_record_key(&executor.provider_name);
        self.served().iter().any(|s| provider_record_key(s) == seat)
    }

    fn bench(&self, seat: &str, since: f64) -> f64 {
        self.health.get_entry(seat).unwrap().cooldown_until() - since
    }
}

fn providers_of(usages: &[TaskUsageEvent]) -> Vec<(&str, f64, f64)> {
    usages
        .iter()
        .map(|u| (u.provider.as_str(), u.input_tokens, u.output_tokens))
        .collect()
}

#[test]
fn provider_chain_anthropic_strict_no_other_seat_exists_so_no_cross_provider_reviewer_is_claimed() {
    run(async {
        let s = seats(&["anthropic"], true, up);
        let executor = s.executor();
        assert!(s.alternate(&executor).is_none());
        // The strategy's reviewer under the other spelling is the same seat, not an alternate.
        let mut same_seat = executor.clone();
        same_seat.role = ExecutionRole::Reviewer;
        same_seat.provider_name = "claude".to_owned();
        assert!(s.resolve(&same_seat, &executor).is_none());
    });
}

#[test]
fn provider_chain_anthropic_openai_the_alternate_reviewer_is_openai() {
    run(async {
        for strict in [true, false] {
            let s = seats(&["anthropic", "openai"], strict, up);
            let executor = s.executor();
            let reviewer = s.alternate(&executor).unwrap();
            assert_eq!(reviewer.provider_name, "openai", "{strict}");
            assert!(reviewer.provider.name().to_lowercase().contains("openai"));
            let mut same_seat = executor.clone();
            same_seat.role = ExecutionRole::Reviewer;
            same_seat.provider_name = "claude".to_owned();
            let reviewer = s.resolve(&same_seat, &executor).unwrap();
            assert_eq!(reviewer.provider_name, "openai", "{strict}");
        }
    });
}

#[test]
fn a_reviewer_on_another_seat_is_kept_as_the_strategy_chose_it() {
    run(async {
        let s = seats(&["anthropic", "openai"], true, up);
        let executor = s.executor();
        let chosen = Fixed::new("openai", false, APPROVES, (1.0, 1.0));
        let mut openai = s.assignment(ExecutionRole::Reviewer, "openai", chosen, "routed");
        openai.model_id = Some("gpt-5.4".to_owned());
        let reviewer = s.resolve(&openai, &executor).unwrap();
        assert_eq!(reviewer.role, ExecutionRole::Reviewer);
        assert_eq!(reviewer.provider_name, "openai");
        assert_eq!(reviewer.model_id.as_deref(), Some("gpt-5.4"));
        assert_eq!(reviewer.reason, "routed");
    });
}

#[test]
fn the_alternate_reviewer_openai_fails_at_call_time_and_the_review_fails_closed() {
    run(async {
        let s = seats(
            &["anthropic", "openai"],
            true,
            openai_fails(503, "service unavailable"),
        );
        let executor = s.executor();
        let reviewer = s.alternate(&executor);
        assert_eq!(reviewer.as_ref().unwrap().provider_name, "openai");
        let checked = s.consensus(&executor, reviewer, 0.0).await;
        assert!(!s.reached(&executor));
        // Nothing reviewed: no verdict to act on, and the reviewer's phase failed.
        assert!(checked.verdict.is_none());
        assert_eq!(checked.outcomes, [("openai".to_owned(), "failed")]);
    });
}

#[test]
fn the_strategys_reviewer_on_another_seat_the_chain_built_for_it_is_not_what_reviews() {
    run(async {
        let s = seats(
            &["anthropic", "openai"],
            true,
            openai_fails(503, "service unavailable"),
        );
        let executor = s.executor();
        let chained = s.manager.get_provider_by_name("openai", None).unwrap();
        let routed = s.assignment(
            ExecutionRole::Reviewer,
            "openai",
            chained,
            "routed to openai for code review",
        );
        let reviewer = s.resolve(&routed, &executor).unwrap();
        assert_eq!(reviewer.provider_name, "openai");
        assert_eq!(reviewer.reason, routed.reason);
        let checked = s.consensus(&executor, Some(reviewer), 0.0).await;
        assert!(!s.reached(&executor), "{:?}", s.served());
        assert!(checked.verdict.is_none());
    });
}

#[test]
fn a_healthy_openai_reviews_on_its_own_and_its_approval_stands() {
    run(async {
        let s = seats(&["anthropic", "openai"], true, up);
        let executor = s.executor();
        let reviewer = s.alternate(&executor);
        let checked = s.consensus(&executor, reviewer, 0.0).await;
        assert_eq!(s.served(), ["openai"]);
        assert!(checked.verdict.unwrap().agreed);
    });
}

#[test]
fn a_benched_openai_is_not_picked_a_bare_reviewer_has_no_chain_to_step_past_the_bench() {
    run(async {
        let s = seats(&["anthropic", "openai"], true, up);
        s.health
            .record_credential_rejected("openai", "401 invalid key", None)
            .unwrap();
        let executor = s.executor();
        assert!(s.alternate(&executor).is_none());
    });
}

#[test]
fn a_seat_that_cannot_be_built_gives_no_reviewer_not_a_chain_of_the_seats_that_remain() {
    run(async {
        // Claude is keyed only as `anthropic`: it is listed and cannot be built.
        let s = seats_keyed(&["anthropic", "openai"], &["openai", "anthropic"], true, up);
        let executor = s.executor();
        assert_eq!(executor.provider_name, "openai");
        assert!(s.alternate(&executor).is_none());
    });
}

#[test]
fn a_seat_that_cannot_be_built_does_not_end_the_search_while_another_seat_can_review() {
    run(async {
        let s = seats_keyed(
            &["anthropic", "openai", "deepseek"],
            &["openai", "anthropic", "deepseek"],
            true,
            up,
        );
        let executor = s.executor();
        let reviewer = s.alternate(&executor).unwrap();
        assert_eq!(reviewer.provider_name, "deepseek");
        assert_eq!(
            reviewer.provider.name().to_lowercase(),
            "deepseek",
            "a bare seat, not a chain"
        );
    });
}

// ─── a bare reviewer that fails at call time ─────────────────────────────────

#[test]
fn its_own_failure_benches_it_so_the_next_critical_steps_do_not_call_it_again() {
    run(async {
        for (status, message) in [(503, "service unavailable"), (401, "invalid key")] {
            let s = seats(
                &["anthropic", "openai"],
                true,
                openai_fails(status, message),
            );
            let executor = s.executor();
            let mut reviewers = Vec::new();
            let mut requests = Vec::new();
            for _ in 0..3 {
                let reviewer = s.alternate(&executor);
                reviewers.push(reviewer.as_ref().map(|r| r.provider_name.clone()));
                s.consensus(&executor, reviewer, 0.0).await;
                requests.push(s.served().len());
            }
            assert!(requests[0] > 0, "{status}");
            assert_eq!(requests, [requests[0]; 3], "{status}");
            assert!(s.served().iter().all(|seat| seat == "openai"));
            assert_eq!(reviewers, [Some("openai".to_owned()), None, None]);
            assert!(!s.health.is_available("openai"));
        }
    });
}

#[test]
fn its_outage_is_reported_as_no_review_not_as_a_second_models_objection() {
    run(async {
        let s = seats(
            &["anthropic", "openai"],
            true,
            openai_fails(503, "service unavailable"),
        );
        let executor = s.executor();
        let reviewer = s.alternate(&executor);
        let checked = s.consensus(&executor, reviewer, 0.0).await;
        assert!(checked.verdict.is_none());
        assert_eq!(checked.outcomes, [("openai".to_owned(), "failed")]);
    });
}

#[test]
fn a_reviewer_that_answers_is_healthy_again_an_old_blip_does_not_count_toward_a_bench() {
    run(async {
        let s = seats(&["anthropic", "openai"], true, up);
        s.health.record_failure("openai", "a blip");
        let executor = s.executor();
        let reviewer = s.alternate(&executor);
        let checked = s.consensus(&executor, reviewer, 0.0).await;
        assert!(checked.verdict.unwrap().agreed);
        let entry = s.health.get_entry("openai").unwrap();
        assert_eq!(entry.consecutive_failures(), 0.0);
    });
}

#[test]
fn a_bare_reviewer_is_benched_as_long_as_the_executors_chain_benches_its_member() {
    run(async {
        for (status, message, chain_bench_ms) in [
            (503, "service unavailable", 5.0 * 60_000.0),
            (403, "quota exceeded for this key", 8.0 * 60.0 * 60_000.0),
        ] {
            let s = seats(
                &["anthropic", "openai"],
                true,
                openai_fails(status, message),
            );
            let executor = s.executor();
            let before = date_now();
            let reviewer = s.alternate(&executor);
            s.consensus(&executor, reviewer, 0.0).await;
            let bench = s.bench("openai", before);
            assert!(bench >= chain_bench_ms, "{status}: {bench}");
        }
    });
}

// ─── a bare reviewer that answers with nothing ───────────────────────────────

#[test]
fn an_empty_answer_is_no_review_and_repeated_ones_bench_the_seat_as_a_chain_would() {
    run(async {
        for text in [
            "",
            "<reasoning>Do I agree with the endpoint change? First the retry path",
        ] {
            let s = seats(&["anthropic", "openai"], true, openai_says(text));
            let executor = s.executor();
            let mut reviewers = Vec::new();
            let mut checks = Vec::new();
            for _ in 0..3 {
                let reviewer = s.alternate(&executor);
                reviewers.push(reviewer.as_ref().map(|r| r.provider_name.clone()));
                checks.push(s.consensus(&executor, reviewer, 0.0).await);
            }
            assert!(checks.iter().all(|c| c.verdict.is_none()), "{text:?}");
            let outcomes: Vec<_> = checks.iter().flat_map(|c| c.outcomes.clone()).collect();
            let failed = ("openai".to_owned(), "failed");
            assert_eq!(outcomes, [failed.clone(), failed]);
            // The empty answer still cost tokens, booked to the seat that spent them.
            assert_eq!(providers_of(&checks[0].usages), [("openai", 10.0, 5.0)]);
            assert_eq!(s.served(), ["openai", "openai"]);
            let openai = Some("openai".to_owned());
            assert_eq!(reviewers, [openai.clone(), openai, None]);
            assert!(!s.health.is_available("openai"));
        }
    });
}

// ─── a reviewer slower than the consensus budget ─────────────────────────────

#[test]
fn a_slow_reviewer_is_not_benched_the_callers_deadline_is_not_the_seats_failure() {
    run(async {
        let s = seats(&["anthropic", "openai"], true, |seat| {
            if seat == "openai" {
                Act::Stalls
            } else {
                up(seat)
            }
        });
        let executor = s.executor();
        let mut verdicts = Vec::new();
        for _ in 0..3 {
            let reviewer = s.alternate(&executor);
            verdicts.push(s.consensus(&executor, reviewer, 20.0).await.verdict);
        }
        assert!(verdicts.iter().all(Option::is_none));
        assert_eq!(s.served(), ["openai", "openai", "openai"]);
        assert!(s.health.get_entry("openai").is_none());
    });
}

#[test]
fn a_seat_that_refuses_inside_the_budget_is_still_recorded() {
    run(async {
        let s = seats(
            &["anthropic", "openai"],
            true,
            openai_fails(503, "service unavailable"),
        );
        let executor = s.executor();
        let reviewer = s.alternate(&executor);
        s.consensus(&executor, reviewer, 60_000.0).await;
        assert!(!s.health.is_available("openai"));
    });
}

// ─── the reviewer's spend is booked to the seat that served it ───────────────

#[test]
fn a_bare_reviewer_named_by_its_display_label_is_booked_under_its_canonical_seat() {
    run(async {
        let s = seats(&["anthropic", "openai"], true, up);
        let executor = s.executor();
        let reviewer = s.alternate(&executor);
        assert_eq!(reviewer.as_ref().unwrap().provider.name(), "OpenAI");
        let checked = s.consensus(&executor, reviewer, 0.0).await;
        assert_eq!(providers_of(&checked.usages), [("openai", 10.0, 5.0)]);
    });
}

#[test]
fn a_chains_served_by_stamp_still_names_the_member_that_answered() {
    run(async {
        let s = seats(
            &["anthropic", "openai"],
            true,
            openai_fails(503, "service unavailable"),
        );
        let executor = s.executor();
        let chained = s.manager.get_provider_by_name("openai", None).unwrap();
        let reviewer = s.assignment(
            ExecutionRole::Reviewer,
            "openai",
            chained,
            "a chain, as getProviderByName builds it",
        );
        let checked = s.consensus(&executor, Some(reviewer), 0.0).await;
        // The chain fell over to the Claude member; that stamp is the booking.
        let booked: Vec<String> = providers_of(&checked.usages)
            .iter()
            .map(|(name, ..)| provider_record_key(name))
            .collect();
        assert_eq!(booked, ["claude"], "{:?}", checked.usages);
    });
}
