//! The cases of `agents/multi/agent-manager.test.ts`, by name. The stand-in's
//! `handle_message` answers nothing, as the orchestrator's does: where the original read
//! "mock response" back, the case checks that the orchestrator got the message.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod agent_manager_support;

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use agent_manager_support::{Fx, Tasks, memory_of, route, run, submitted, takes_entries};
use sb_agent::agents::orchestrator::FrameworkKnowledge;
use sb_agent::error::AgentError;
use sb_budget::budget::budget_config_store::{BudgetConfigUpdate, SubLimitsUpdate};
use sb_codeintel::intelligence::framework::framework_prompt_generator::Trim;
use sb_contracts::agents::multi::agent_types::{AgentInstance, AgentStatus, resolve_agent_key};
use sb_contracts::channels::channel_messages_interface::ChannelType;
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::memory::memory_interface::IMemoryManager;
use sb_contracts::tasks::types::TaskUsageEvent;
use sb_contracts::traits::MonitorSink;
use sb_memory::memory::unified::user_profile_store::UserProfileStore;
use sb_orchestrate::agents::multi::agent_manager::AgentManager;
use sb_rt::{Task, sleep, start, yield_now};

async fn hello(fx: &Fx, manager: &Rc<AgentManager>) -> Option<String> {
    route(manager, fx.msg("chat-1", "Hello")).await
}

async fn say(fx: &Fx, manager: &Rc<AgentManager>, chat: &str) -> Option<String> {
    route(manager, fx.msg(chat, "Hello")).await
}

fn timeout(manager: &Fx, idle_ms: f64, max: f64) -> Rc<AgentManager> {
    manager.manager_with(|o| {
        o.config.idle_timeout_ms = idle_ms;
        o.config.max_concurrent = max;
    })
}

fn key(chat: &str) -> String {
    resolve_agent_key(&ChannelType::from("web"), chat)
}

fn usage() -> TaskUsageEvent {
    TaskUsageEvent {
        provider: "claude".to_owned(),
        model: None,
        input_tokens: 100_000.0,
        output_tokens: 50_000.0,
        cache_creation_input_tokens: None,
        cache_read_input_tokens: None,
    }
}

async fn settle() {
    for _ in 0..50 {
        yield_now().await;
    }
    sleep(1.0).await;
}

// ─── routing & isolation ────────────────────────────────────────────────────

#[test]
fn routes_first_message_to_a_lazily_created_agent() {
    run(async |fx| {
        let manager = fx.manager();
        assert_eq!(hello(&fx, &manager).await, None);
        assert_eq!(fx.seen.last().times("handleMessage"), 1);
        assert_eq!(manager.get_active_count(), 1);
    });
}

#[test]
fn routes_same_channel_type_chat_id_to_the_same_agent() {
    run(async |fx| {
        let manager = fx.manager();
        route(&manager, fx.msg("chat-1", "Hello 1")).await;
        route(&manager, fx.msg("chat-1", "Hello 2")).await;
        assert_eq!(manager.get_active_count(), 1);
    });
}

#[test]
fn reuses_the_same_agent_when_a_stable_conversation_id_survives_chat_session_changes() {
    run(async |fx| {
        let manager = fx.manager();
        for chat in ["chat-1", "chat-2"] {
            let mut msg = fx.msg(chat, "Hello");
            msg.conversation_id = Some("stable-web-profile".to_owned());
            route(&manager, msg).await;
        }
        assert_eq!(manager.get_active_count(), 1);
        assert_eq!(manager.get_all_agents().unwrap()[0].chat_id, "chat-2");
    });
}

fn two_agents(first: (&'static str, &'static str), second: (&'static str, &'static str)) {
    run(async move |fx| {
        let manager = fx.manager();
        for (channel, chat) in [first, second] {
            let mut msg = fx.msg(chat, "Hello");
            msg.channel_type = ChannelType::from(channel);
            route(&manager, msg).await;
        }
        assert_eq!(manager.get_active_count(), 2);
    });
}

#[test]
fn creates_different_agents_for_different_channel_type_chat_id() {
    two_agents(("web", "chat-1"), ("telegram", "chat-2"));
}

#[test]
fn creates_different_agents_for_same_chat_id_but_different_channel_type() {
    two_agents(("web", "chat-1"), ("telegram", "chat-1"));
}

#[test]
fn each_agent_has_its_own_orchestrator() {
    run(async |fx| {
        let manager = fx.manager();
        say(&fx, &manager, "chat-1").await;
        say(&fx, &manager, "chat-2").await;
        assert_eq!(manager.get_all_agents().unwrap().len(), 2);
        assert_eq!(fx.seen.stands.borrow().len(), 2);
    });
}

#[test]
fn each_agent_has_isolated_memory_path_under_agents_agent_id() {
    run(async |fx| {
        let manager = fx.manager();
        hello(&fx, &manager).await;
        assert_eq!(manager.get_all_agents().unwrap().len(), 1);
        let held: Vec<String> = std::fs::read_dir(format!("{}/agents", fx.base()))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(held, [fx.row(0).id]);
        // The memory writes there.
        assert!(takes_entries(&memory_of(&fx, 0)).await);
        let files = std::fs::read_dir(format!("{}/agents/{}", fx.base(), held[0])).unwrap();
        assert!(files.count() > 0);
    });
}

#[test]
fn submits_plain_messages_to_the_background_task_system_when_configured() {
    run(async |fx| {
        let manager = fx.manager();
        let (submitter, calls) = submitted();
        manager.set_background_task_submitter(submitter);
        let response = route(&manager, fx.msg("chat-1", "Handle this in background")).await;
        assert_eq!(response, None);
        assert_eq!(calls.borrow().len(), 1);
        let (msg, agent, orchestrator) = calls.borrow()[0].clone();
        assert_eq!(msg.chat_id, "chat-1");
        assert_eq!(msg.text.to_string_lossy(), "Handle this in background");
        assert_eq!(agent.key, key("chat-1"));
        assert!(std::ptr::addr_eq(
            Rc::as_ptr(&orchestrator),
            Rc::as_ptr(&fx.seen.stand(0))
        ));
        assert_eq!(fx.seen.stand(0).times("handleMessage"), 0);
    });
}

fn bursting(fx: &Fx, window_ms: f64) -> Rc<AgentManager> {
    fx.manager_with(|o| {
        o.message_burst_window_ms = Some(window_ms);
        o.max_burst_messages = Some(8.0);
    })
}

#[test]
fn batches_consecutive_background_messages_for_the_same_conversation_when_burst_mode_is_enabled() {
    run(async |fx| {
        let manager = bursting(&fx, 25.0);
        let (submitter, calls) = submitted();
        manager.set_background_task_submitter(submitter);
        route(&manager, fx.msg("chat-1", "part one")).await;
        route(&manager, fx.msg("chat-1", "part two")).await;
        assert!(calls.borrow().is_empty());
        sleep(25.0).await;
        settle().await;
        assert_eq!(calls.borrow().len(), 1);
        let (msg, _, orchestrator) = calls.borrow()[0].clone();
        let text = msg.text.to_string_lossy();
        assert!(text.contains("part one") && text.contains("part two"));
        assert!(std::ptr::addr_eq(
            Rc::as_ptr(&orchestrator),
            Rc::as_ptr(&fx.seen.stand(0))
        ));
        assert_eq!(
            fx.seen.sent.borrow().as_slice(),
            [(
                "chat-1".to_owned(),
                "I’m combining your 2 consecutive messages into one ordered request.".to_owned()
            )]
        );
    });
}

#[test]
fn acknowledges_when_a_background_follow_up_is_queued_behind_an_active_task() {
    run(async |fx| {
        let manager = bursting(&fx, 25.0);
        let (submitter, calls) = submitted();
        manager.set_background_task_submitter(submitter);
        let tasks = Tasks::default();
        tasks.rows.borrow_mut().push(("chat-1", None, None));
        manager.set_task_manager(Rc::new(tasks));
        route(&manager, fx.msg("chat-1", "follow up while busy")).await;
        sleep(25.0).await;
        settle().await;
        assert_eq!(calls.borrow().len(), 1);
        assert_eq!(
            fx.seen.sent.borrow()[0].1,
            "I queued your latest message and will pick it up as soon as the current task finishes."
        );
    });
}

#[test]
fn passes_the_shared_user_profile_store_into_per_agent_orchestrators() {
    run(async |fx| {
        let db = sb_sqlite::Db::spawn().unwrap();
        let store =
            Rc::new(UserProfileStore::new(db.clone(), db.open(":memory:").unwrap()).unwrap());
        let given = store.clone();
        let manager = fx.manager_with(|o| o.user_profile_store = Some(given));
        hello(&fx, &manager).await;
        let held = fx.seen.built.borrow()[0]
            .user_profile_store
            .clone()
            .unwrap();
        assert!(Rc::ptr_eq(&held, &store));
    });
}

#[test]
fn passes_streaming_enabled_into_per_agent_orchestrators_n_3() {
    run(async |fx| {
        let manager = fx.manager();
        hello(&fx, &manager).await;
        assert_eq!(fx.seen.built.borrow()[0].streaming_enabled, Some(false));
    });
}

#[test]
fn passes_the_shared_provider_router_into_per_agent_orchestrators_n_2() {
    run(async |fx| {
        let router = Rc::new(agent_manager_support::router(&fx));
        let given = router.clone();
        let manager = fx.manager_with(|o| o.provider_router = Some(given));
        hello(&fx, &manager).await;
        let held = fx.seen.built.borrow()[0].provider_router.clone().unwrap();
        assert!(Rc::ptr_eq(&held, &router));
    });
}

#[test]
fn gives_per_agent_orchestrators_the_task_checkpoint_store_so_budget_and_provider_stops_can_be_resumed()
 {
    run(async |fx| {
        let store = Rc::new(agent_manager_support::checkpoints(&fx));
        let given = store.clone();
        let manager = fx.manager_with(|o| o.task_checkpoint_store = Some(given));
        hello(&fx, &manager).await;
        let held = fx.seen.stand(0).checkpoints.borrow().clone().unwrap();
        assert!(Rc::ptr_eq(&held, &store));
    });
}

/// What a bus carries is one value for all its clones, and another for another bus.
type Mark = std::cell::Cell<u8>;

#[test]
fn wires_the_shared_workspace_runtime_into_existing_and_future_per_agent_orchestrators() {
    run(async |fx| {
        let manager = fx.manager();
        hello(&fx, &manager).await;
        let bus = sb_rt::Bus::new(|_| {}, sb_rt::date_now);
        let lifecycle: Rc<dyn MonitorSink> = Rc::new(agent_manager_support::NoMonitor);
        manager.set_workspace_runtime(bus.clone(), lifecycle.clone());
        say(&fx, &manager, "chat-2").await;
        for at in [0, 1] {
            let stand = fx.seen.stand(at);
            let held = stand.bus.borrow().clone().unwrap();
            assert!(Rc::ptr_eq(
                &held.attached::<Mark>(),
                &bus.attached::<Mark>()
            ));
            let held = stand.monitor.borrow().clone().unwrap();
            assert!(std::ptr::addr_eq(Rc::as_ptr(&held), Rc::as_ptr(&lifecycle)));
        }
    });
}

/// A case of `framework-prompt-propagation.test.ts` that the orchestrator's unit left here.
#[test]
fn agent_manager_passes_its_accessor_through_to_the_sub_agent_orchestrator() {
    run(async |fx| {
        let generator: Rc<dyn FrameworkKnowledge> = Rc::new(Marker);
        let asked = Rc::new(std::cell::Cell::new(0));
        let (given, count) = (generator.clone(), asked.clone());
        let manager = fx.manager_with(|o| {
            o.framework_prompt_generator = Some(Rc::new(move || {
                count.set(count.get() + 1);
                Some(given.clone())
            }));
        });
        hello(&fx, &manager).await;
        assert_eq!(asked.get(), 1);
        let held = fx.seen.stand(0).generator.borrow().clone().unwrap();
        assert!(std::ptr::addr_eq(Rc::as_ptr(&held), Rc::as_ptr(&generator)));
    });
}

struct Marker;

impl FrameworkKnowledge for Marker {
    fn build_framework_knowledge_section(&self) -> Result<Option<sb_js::JsString>, AgentError> {
        Ok(None)
    }
    fn get_last_trim(&self) -> Option<Trim> {
        None
    }
}

// ─── buffered burst messages on shutdown / stop ─────────────────────────────

/// The drops one site logged: the ring is one for the process, and the cases run side by side.
fn drops(site: &str) -> Vec<sb_log::logger::LogEntry> {
    let site = sb_js::JsString::from(site);
    sb_log::logger::get_log_ring_buffer()
        .into_iter()
        .filter(|l| {
            l.message
                .to_string_lossy()
                .starts_with("Buffered burst messages dropped")
                && l.meta.as_ref().is_some_and(|meta| {
                    meta.get("site").and_then(|held| held.as_str()) == Some(&site)
                })
        })
        .collect()
}

#[test]
fn shutdown_names_every_un_submitted_message_it_drops() {
    agent_manager_support::logged();
    run(async |fx| {
        let manager = bursting(&fx, 60_000.0);
        let (submitter, calls) = submitted();
        manager.set_background_task_submitter(submitter);
        route(
            &manager,
            fx.msg("chat-1", "chart the greenhouse humidity log"),
        )
        .await;
        route(&manager, fx.msg("chat-1", "and flag the dry beds")).await;
        assert!(calls.borrow().is_empty());
        assert!(fx.seen.sent.borrow().is_empty());
        let before = drops("shutdown").len();
        start(manager.clone().shutdown()).await.unwrap();
        assert!(calls.borrow().is_empty());
        let after = drops("shutdown");
        assert_eq!(after.len(), before + 1, "the drop was silent");
        let meta = sb_js::json::stringify(&sb_js::json::Value::Object(
            after.last().unwrap().meta.clone().unwrap(),
        ))
        .unwrap();
        assert!(meta.contains(r#""messages":2"#), "{meta}");
        assert!(meta.contains(r#""chatIds":["chat-1"]"#), "{meta}");
        assert!(meta.contains("chart the greenhouse humidity log"), "{meta}");
    });
}

#[test]
fn stop_agent_tells_the_user_which_buffered_messages_were_not_started() {
    agent_manager_support::logged();
    run(async |fx| {
        let manager = bursting(&fx, 60_000.0);
        let (submitter, calls) = submitted();
        manager.set_background_task_submitter(submitter);
        route(
            &manager,
            fx.msg("chat-1", "chart the greenhouse humidity log"),
        )
        .await;
        let agent = fx.row(0);
        let before = drops("stopAgent").len();
        start(manager.clone().stop_agent(agent.id, false))
            .await
            .unwrap();
        assert!(calls.borrow().is_empty());
        let (chat, text) = fx.seen.sent.borrow()[0].clone();
        assert_eq!(chat, "chat-1");
        let at = text.find("1 message").unwrap();
        let rest = &text.get(at..).unwrap();
        let not = rest.find("not started").unwrap();
        assert!(
            rest.get(not..)
                .unwrap()
                .contains("chart the greenhouse humidity log")
        );
        assert_eq!(drops("stopAgent").len(), before + 1);
    });
}

// ─── budget enforcement ─────────────────────────────────────────────────────

#[test]
fn seeds_a_new_agents_cap_from_the_unified_sub_limits_agent_default_usd_the_portal_writes_not_the_boot_time_env_default()
 {
    run(async |fx| {
        let unified = fx.unified();
        unified
            .update_config(&BudgetConfigUpdate {
                sub_limits: Some(SubLimitsUpdate {
                    daemon_daily_usd: Some(0.0),
                    agent_default_usd: Some(2.0),
                    verification_pct: Some(0.15),
                }),
                ..BudgetConfigUpdate::default()
            })
            .unwrap();
        let manager = fx.manager();
        manager.set_unified_budget_manager(unified);
        hello(&fx, &manager).await;
        let agent = fx.row(0);
        assert_eq!(agent.budget_cap_usd, 2.0);
        fx.tracker
            .record_cost(&agent.id, 2.5, Some(&agent_manager_support::cost("claude")))
            .unwrap();
        let reply = hello(&fx, &manager).await.unwrap();
        assert!(
            reply.contains("Agent budget exceeded ($2.50 / $2.00)"),
            "{reply}"
        );
    });
}

#[test]
fn records_per_agent_usage_from_orchestrator_token_callbacks() {
    run(async |fx| {
        *fx.seen.usage.borrow_mut() = Some(usage());
        let manager = fx.manager();
        hello(&fx, &manager).await;
        let agent = fx.row(0);
        let spent = fx
            .tracker
            .get_agent_usage(&agent.id, Some(agent.budget_cap_usd))
            .unwrap();
        assert!(spent.used_usd > 0.0);
    });
}

#[test]
fn books_one_usage_event_once_with_the_unified_manager_wired_not_again_as_daemon_spend() {
    run(async |fx| {
        let unified = fx.unified();
        let manager = fx.manager();
        manager.set_unified_budget_manager(unified);
        *fx.seen.usage.borrow_mut() = Some(usage());
        hello(&fx, &manager).await;
        let agent = fx.row(0);
        let per_agent = fx
            .tracker
            .get_agent_usage(&agent.id, Some(agent.budget_cap_usd))
            .unwrap()
            .used_usd;
        assert!(per_agent > 0.0);
        let rows = fx
            .budget_store()
            .all("SELECT cost_usd FROM budget_entries", Vec::new())
            .unwrap();
        assert_eq!(rows.len(), 1);
        let total = match rows[0].get("cost_usd") {
            Some(sb_js::json::Value::Number(n)) => *n,
            other => panic!("{other:?}"),
        };
        assert!((total - per_agent).abs() < 1e-10);
    });
}

fn spend(fx: &Fx, agent: &AgentInstance, usd: f64) {
    fx.tracker.record_cost(&agent.id, usd, None).unwrap();
}

#[test]
fn rejects_message_when_agent_budget_is_exceeded() {
    run(async |fx| {
        let manager = fx.manager();
        hello(&fx, &manager).await;
        spend(&fx, &fx.row(0), 6.0);
        assert!(hello(&fx, &manager).await.unwrap().contains("budget"));
    });
}

#[test]
fn emits_agent_budget_exceeded_event_when_budget_hit() {
    run(async |fx| {
        let manager = fx.manager();
        hello(&fx, &manager).await;
        spend(&fx, &fx.row(0), 6.0);
        hello(&fx, &manager).await;
        assert_eq!(fx.seen.count("agent:budget_exceeded"), 1);
    });
}

#[test]
fn other_agents_are_unaffected_when_one_exceeds_budget() {
    run(async |fx| {
        let manager = fx.manager();
        say(&fx, &manager, "chat-1").await;
        say(&fx, &manager, "chat-2").await;
        let first = fx
            .registry
            .get_all()
            .unwrap()
            .into_iter()
            .find(|a| a.chat_id == "chat-1")
            .unwrap();
        spend(&fx, &first, 6.0);
        assert!(
            say(&fx, &manager, "chat-1")
                .await
                .unwrap()
                .contains("budget")
        );
        assert_eq!(say(&fx, &manager, "chat-2").await, None);
        assert_eq!(fx.seen.stand(1).times("handleMessage"), 2);
    });
}

// ─── stopped agent ──────────────────────────────────────────────────────────

async fn stop(manager: &Rc<AgentManager>, id: &str, force: bool) {
    start(manager.clone().stop_agent(id.to_owned(), force))
        .await
        .unwrap();
}

async fn start_again(manager: &Rc<AgentManager>, id: &str) {
    start(manager.clone().start_agent(id.to_owned()))
        .await
        .unwrap();
}

#[test]
fn rejects_messages_for_stopped_agents() {
    run(async |fx| {
        let manager = fx.manager();
        hello(&fx, &manager).await;
        stop(&manager, &fx.row(0).id, false).await;
        assert!(hello(&fx, &manager).await.unwrap().contains("stopped"));
    });
}

#[test]
fn emits_agent_stopped_event() {
    run(async |fx| {
        let manager = fx.manager();
        hello(&fx, &manager).await;
        stop(&manager, &fx.row(0).id, false).await;
        assert_eq!(fx.seen.count("agent:stopped"), 1);
    });
}

#[test]
fn start_agent_resumes_a_stopped_agent() {
    run(async |fx| {
        let manager = fx.manager();
        hello(&fx, &manager).await;
        let id = fx.row(0).id;
        stop(&manager, &id, false).await;
        start_again(&manager, &id).await;
        assert_eq!(hello(&fx, &manager).await, None);
        assert_eq!(fx.seen.stand(0).times("handleMessage"), 2);
    });
}

#[test]
fn force_stop_releases_live_resources_so_start_agent_reloads_cleanly() {
    run(async |fx| {
        let manager = fx.manager();
        hello(&fx, &manager).await;
        let id = fx.row(0).id;
        assert_eq!(manager.get_active_count(), 1);
        assert!(manager.get_live_orchestrator(&id).is_some());
        stop(&manager, &id, true).await;
        assert_eq!(manager.get_active_count(), 0);
        assert!(manager.get_live_orchestrator(&id).is_none());
        start_again(&manager, &id).await;
        assert_eq!(manager.get_active_count(), 1);
        assert_eq!(hello(&fx, &manager).await, None);
        assert_eq!(fx.seen.last().times("handleMessage"), 1);
    });
}

// ─── lifecycle events ───────────────────────────────────────────────────────

#[test]
fn emits_agent_created_on_first_message_for_a_new_key() {
    run(async |fx| {
        let manager = fx.manager();
        hello(&fx, &manager).await;
        assert_eq!(fx.seen.count("agent:created"), 1);
    });
}

#[test]
fn does_not_emit_agent_created_on_subsequent_messages_for_same_key() {
    run(async |fx| {
        let manager = fx.manager();
        hello(&fx, &manager).await;
        hello(&fx, &manager).await;
        assert_eq!(fx.seen.count("agent:created"), 1);
    });
}

// ─── max concurrent enforcement ─────────────────────────────────────────────

#[test]
fn evicts_oldest_idle_agent_when_at_max_concurrent_limit() {
    run(async |fx| {
        let manager = timeout(&fx, 10_000.0, 2.0);
        say(&fx, &manager, "chat-1").await;
        sleep(1000.0).await;
        say(&fx, &manager, "chat-2").await;
        assert_eq!(manager.get_active_count(), 2);
        // The sweep of the interval would take both: the clock passes it between sweeps.
        sleep(9_500.0).await;
        say(&fx, &manager, "chat-3").await;
        assert_eq!(manager.get_active_count(), 2);
    });
}

#[test]
fn emits_agent_evicted_when_evicting_for_max_concurrent() {
    run(async |fx| {
        let manager = timeout(&fx, 10_000.0, 1.0);
        say(&fx, &manager, "chat-1").await;
        sleep(10_500.0).await;
        say(&fx, &manager, "chat-2").await;
        assert_eq!(fx.seen.count("agent:evicted"), 1);
    });
}

#[test]
fn does_not_evict_active_agents_when_all_are_within_idle_timeout_c4() {
    run(async |fx| {
        let manager = timeout(&fx, 60_000.0, 2.0);
        for chat in ["chat-1", "chat-2", "chat-3"] {
            say(&fx, &manager, chat).await;
            sleep(1000.0).await;
        }
        assert_eq!(manager.get_active_count(), 3);
        assert_eq!(fx.seen.count("agent:evicted"), 0);
    });
}

// ─── idle eviction ──────────────────────────────────────────────────────────

#[test]
fn evicts_agents_inactive_longer_than_idle_timeout_ms() {
    run(async |fx| {
        let manager = timeout(&fx, 10_000.0, 10.0);
        say(&fx, &manager, "chat-1").await;
        assert_eq!(manager.get_active_count(), 1);
        sleep(10_500.0).await;
        manager.evict_idle_agents();
        assert_eq!(manager.get_active_count(), 0);
        assert_eq!(fx.seen.stand(0).times("dispose"), 1);
    });
}

#[test]
fn emits_agent_evicted_for_each_evicted_idle_agent() {
    run(async |fx| {
        let manager = timeout(&fx, 10_000.0, 10.0);
        say(&fx, &manager, "chat-1").await;
        say(&fx, &manager, "chat-2").await;
        sleep(10_500.0).await;
        manager.evict_idle_agents();
        assert_eq!(fx.seen.count("agent:evicted"), 2);
    });
}

/// A listener that sweeps again while the first agent is closing leaves the outer sweep with a
/// key that is gone.
#[test]
fn a_sweep_that_reaches_an_agent_already_removed_is_an_unhandled_rejection() {
    struct SweepsAgain(RefCell<Weak<AgentManager>>);
    impl sb_rt::Emit<LearningEvent> for SweepsAgain {
        fn emit(&self, event: &LearningEvent) {
            if matches!(event, LearningEvent::AgentEvicted(_))
                && let Some(manager) = self.0.borrow().upgrade()
            {
                manager.evict_idle_agents();
            }
        }
    }

    let rejected = Rc::new(RefCell::new(Vec::new()));
    let seen = rejected.clone();
    let hooks = sb_rt::Hooks {
        rejection: Box::new(move |_, thrown| seen.borrow_mut().push(thrown.0.clone())),
        ..sb_rt::Hooks::default()
    };
    sb_rt::run_with(hooks, async {
        sb_rt::use_virtual_time();
        let fx = Fx::new();
        let listener = Rc::new(SweepsAgain(RefCell::default()));
        let mut options = fx.options();
        options.config.idle_timeout_ms = 10_000.0;
        options.event_bus = listener.clone();
        let manager = AgentManager::new(options);
        *listener.0.borrow_mut() = Rc::downgrade(&manager);
        say(&fx, &manager, "chat-1").await;
        say(&fx, &manager, "chat-2").await;
        sleep(10_500.0).await;
        manager.evict_idle_agents();
        sleep(1.0).await;
        assert_eq!(manager.get_active_count(), 0);
        start(manager.shutdown()).await.unwrap();
    })
    .unwrap();
    assert_eq!(
        *rejected.borrow(),
        ["Cannot read properties of undefined (reading 'orchestrator')"]
    );
}

#[test]
fn does_not_evict_agents_that_are_still_within_timeout() {
    run(async |fx| {
        let manager = timeout(&fx, 60_000.0, 10.0);
        say(&fx, &manager, "chat-1").await;
        sleep(5_000.0).await;
        manager.evict_idle_agents();
        assert_eq!(manager.get_active_count(), 1);
    });
}

#[test]
fn does_not_evict_an_agent_that_has_an_in_flight_request_eviction_race_guard() {
    run(async |fx| {
        // Under a negative timeout every agent is past it, and there is no interval.
        let manager = timeout(&fx, -1.0, 10.0);
        say(&fx, &manager, "chat-1").await;
        let gate = Task::pending();
        *fx.seen.stand(0).hold_message.borrow_mut() = Some(gate.clone());
        let routed = start(manager.clone().route_message(fx.msg("chat-1", "Hello")));
        settle().await;
        manager.evict_idle_agents();
        assert_eq!(manager.get_active_count(), 1);
        assert_eq!(fx.seen.count("agent:evicted"), 0);
        gate.settle(());
        assert!(routed.await.unwrap().is_none());
        assert_eq!(manager.get_active_count(), 1);
    });
}

fn background(fx: &Fx, max: f64) -> (Rc<AgentManager>, Rc<Tasks>) {
    let manager = timeout(fx, -1.0, max);
    manager.set_background_task_submitter(submitted().0);
    let tasks = Rc::new(Tasks {
        rows: RefCell::default(),
        list_all: true,
    });
    manager.set_task_manager(tasks.clone());
    (manager, tasks)
}

#[test]
fn is_not_evicted_by_the_idle_sweep_until_its_task_ends() {
    run(async |fx| {
        let (manager, tasks) = background(&fx, 10.0);
        say(&fx, &manager, "chat-1").await;
        let id = fx.row(0).id;
        tasks
            .rows
            .borrow_mut()
            .push(("chat-1", None, Some(id.clone())));
        manager.evict_idle_agents();
        assert_eq!(manager.get_active_count(), 1);
        assert!(manager.get_live_orchestrator(&id).is_some());
        assert_eq!(fx.seen.count("agent:evicted"), 0);
        tasks.rows.borrow_mut().clear();
        manager.evict_idle_agents();
        assert_eq!(manager.get_active_count(), 0);
    });
}

#[test]
fn is_matched_by_conversation_when_the_task_carries_no_agent_id() {
    run(async |fx| {
        let (manager, tasks) = background(&fx, 10.0);
        tasks
            .rows
            .borrow_mut()
            .push(("chat-9", Some("stable-conv"), None));
        let mut msg = fx.msg("chat-1", "Hello");
        msg.conversation_id = Some("stable-conv".to_owned());
        route(&manager, msg).await;
        manager.evict_idle_agents();
        assert_eq!(manager.get_active_count(), 1);
    });
}

#[test]
fn is_not_evicted_to_make_room_for_a_new_agent_at_max_concurrent() {
    run(async |fx| {
        let (manager, tasks) = background(&fx, 1.0);
        say(&fx, &manager, "chat-1").await;
        let first = fx.row(0).id;
        tasks
            .rows
            .borrow_mut()
            .push(("chat-1", None, Some(first.clone())));
        say(&fx, &manager, "chat-2").await;
        assert!(manager.get_live_orchestrator(&first).is_some());
        assert_eq!(manager.get_active_count(), 2);
    });
}

#[test]
fn refuses_a_forced_stop_keeping_its_resources_live() {
    run(async |fx| {
        let (manager, tasks) = background(&fx, 10.0);
        tasks.rows.borrow_mut().push(("chat-1", None, None));
        say(&fx, &manager, "chat-1").await;
        let id = fx.row(0).id;
        let refused = start(manager.clone().stop_agent(id.clone(), true))
            .await
            .unwrap_err();
        assert!(
            refused.message.contains("active task"),
            "{}",
            refused.message
        );
        assert!(manager.get_live_orchestrator(&id).is_some());
        assert_eq!(
            manager.get_agent(&id).unwrap().unwrap().status,
            AgentStatus::Active
        );
    });
}

// ─── getAgent / getAllAgents ────────────────────────────────────────────────

#[test]
fn get_agent_returns_agent_info_by_id() {
    run(async |fx| {
        let manager = fx.manager();
        hello(&fx, &manager).await;
        let all = manager.get_all_agents().unwrap();
        assert_eq!(all.len(), 1);
        let found = manager.get_agent(&all[0].id).unwrap().unwrap();
        assert_eq!(found.key, key("chat-1"));
    });
}

#[test]
fn get_all_agents_returns_all_agent_instances() {
    run(async |fx| {
        let manager = fx.manager();
        say(&fx, &manager, "chat-1").await;
        say(&fx, &manager, "chat-2").await;
        assert_eq!(manager.get_all_agents().unwrap().len(), 2);
    });
}

#[test]
fn get_agent_returns_undefined_for_unknown_id() {
    run(async |fx| {
        assert!(fx.manager().get_agent("unknown").unwrap().is_none());
    });
}

// ─── shutdown ───────────────────────────────────────────────────────────────

#[test]
fn closes_all_agent_memory_connections() {
    run(async |fx| {
        let manager = fx.manager();
        say(&fx, &manager, "chat-1").await;
        say(&fx, &manager, "chat-2").await;
        assert_eq!(manager.get_active_count(), 2);
        start(manager.clone().shutdown()).await.unwrap();
        assert_eq!(manager.get_active_count(), 0);
        assert!(!takes_entries(&memory_of(&fx, 0)).await);
        assert!(!takes_entries(&memory_of(&fx, 1)).await);
    });
}

/// Holds the last agent's session writes; its memory stays open until they land.
fn hold_writes(fx: &Fx) -> (Task<()>, Rc<dyn IMemoryManager>) {
    let gate = Task::pending();
    *fx.seen.last().hold_dispose.borrow_mut() = Some(gate.clone());
    let at = fx.seen.built.borrow().len() - 1;
    (gate, memory_of(fx, at))
}

#[test]
fn closes_an_agents_memory_only_after_its_orchestrators_session_writes_have_landed() {
    run(async |fx| {
        let manager = fx.manager();
        // A force stop.
        say(&fx, &manager, "chat-stop").await;
        let (gate, memory) = hold_writes(&fx);
        let stopped = start(manager.clone().stop_agent(fx.row(0).id, true));
        settle().await;
        assert!(takes_entries(&memory).await);
        gate.settle(());
        stopped.await.unwrap();
        assert!(!takes_entries(&memory).await);

        // Process shutdown.
        say(&fx, &manager, "chat-shutdown").await;
        let (gate, memory) = hold_writes(&fx);
        let shut_down = start(manager.clone().shutdown());
        settle().await;
        assert!(takes_entries(&memory).await);
        gate.settle(());
        shut_down.await.unwrap();
        assert!(!takes_entries(&memory).await);
    });
}

#[test]
fn an_idle_eviction_closes_the_memory_only_after_the_session_writes_have_landed() {
    run(async |fx| {
        let manager = timeout(&fx, 10_000.0, 10.0);
        say(&fx, &manager, "chat-idle").await;
        let (gate, memory) = hold_writes(&fx);
        sleep(10_500.0).await;
        manager.evict_idle_agents();
        assert_eq!(manager.get_active_count(), 0);
        settle().await;
        assert!(takes_entries(&memory).await);
        gate.settle(());
        for _ in 0..1000 {
            if !takes_entries(&memory).await {
                break;
            }
            sleep(1.0).await;
        }
        assert!(!takes_entries(&memory).await);
    });
}

// ─── the rest ───────────────────────────────────────────────────────────────

#[test]
fn updates_budget_cap_for_an_agent() {
    run(async |fx| {
        let manager = fx.manager();
        hello(&fx, &manager).await;
        let id = fx.row(0).id;
        manager.set_budget_cap(&id, 20.0).unwrap();
        assert_eq!(
            manager.get_agent(&id).unwrap().unwrap().budget_cap_usd,
            20.0
        );
    });
}

#[test]
fn updates_last_activity_on_each_routed_message() {
    run(async |fx| {
        let manager = fx.manager();
        hello(&fx, &manager).await;
        let first = fx.row(0).last_activity;
        sleep(5000.0).await;
        hello(&fx, &manager).await;
        assert!(fx.row(0).last_activity > first);
    });
}

#[test]
fn syncs_memory_entry_count_back_into_the_registry_after_message_handling() {
    run(async |fx| {
        let manager = fx.manager();
        hello(&fx, &manager).await;
        let memory = memory_of(&fx, 0);
        for _ in 0..12 {
            assert!(takes_entries(&memory).await);
        }
        hello(&fx, &manager).await;
        let agent = fx.row(0);
        assert_eq!(agent.memory_entry_count, 12.0);
        assert_eq!(
            manager
                .get_agent(&agent.id)
                .unwrap()
                .unwrap()
                .memory_entry_count,
            12.0
        );
    });
}

#[test]
fn emits_agent_started_when_resuming_a_stopped_agent() {
    run(async |fx| {
        let manager = fx.manager();
        hello(&fx, &manager).await;
        assert_eq!(fx.seen.count("agent:created"), 1);
        let id = fx.row(0).id;
        stop(&manager, &id, false).await;
        start_again(&manager, &id).await;
        assert_eq!(fx.seen.count("agent:started"), 1);
        assert_eq!(fx.seen.count("agent:created"), 1);
    });
}

#[test]
fn creates_only_one_agent_when_two_concurrent_messages_arrive_for_same_new_key() {
    run(async |fx| {
        let manager = fx.manager();
        let msg = fx.msg("race-test", "Hello");
        let first = start(manager.clone().route_message(msg.clone()));
        let second = start(manager.clone().route_message(msg));
        assert!(first.await.unwrap().is_none());
        assert!(second.await.unwrap().is_none());
        assert_eq!(fx.seen.stand(0).times("handleMessage"), 2);
        assert_eq!(manager.get_active_count(), 1);
        assert_eq!(manager.get_all_agents().unwrap().len(), 1);
    });
}

#[test]
fn evicts_budget_exceeded_agents_past_idle_timeout() {
    run(async |fx| {
        let manager = timeout(&fx, 10_000.0, 10.0);
        say(&fx, &manager, "budget-chat").await;
        spend(&fx, &fx.row(0), 6.0);
        say(&fx, &manager, "budget-chat").await;
        assert_eq!(manager.get_active_count(), 1);
        sleep(10_500.0).await;
        manager.evict_idle_agents();
        assert_eq!(manager.get_active_count(), 0);
    });
}

#[test]
fn resets_evicted_agent_status_to_active_on_reload_via_route_message() {
    run(async |fx| {
        let manager = timeout(&fx, 10_000.0, 10.0);
        say(&fx, &manager, "evict-test").await;
        let id = fx.row(0).id;
        assert_eq!(fx.row(0).status, AgentStatus::Active);
        sleep(10_500.0).await;
        manager.evict_idle_agents();
        assert_eq!(manager.get_active_count(), 0);
        let held = fx.registry.get_by_id(&id).unwrap().unwrap();
        assert_eq!(held.status, AgentStatus::Evicted);
        sleep(5_000.0).await;
        assert_eq!(say(&fx, &manager, "evict-test").await, None);
        assert_eq!(fx.seen.last().times("handleMessage"), 1);
        let held = fx.registry.get_by_id(&id).unwrap().unwrap();
        assert_eq!(held.status, AgentStatus::Active);
        assert_eq!(manager.get_active_count(), 1);
    });
}

#[test]
fn rejects_invalid_agent_id_format_in_build_agent_resources() {
    run(async |fx| {
        let bad = AgentInstance {
            id: "../../../etc/passwd".to_owned(),
            key: "web:hack-attempt".to_owned(),
            channel_type: ChannelType::from("web"),
            chat_id: "hack-attempt".to_owned(),
            status: AgentStatus::Active,
            created_at: 0.0,
            last_activity: 0.0,
            budget_cap_usd: 5.0,
            memory_entry_count: 0.0,
        };
        fx.registry.upsert(&bad).unwrap();
        let manager = fx.manager();
        let refused = start(
            manager
                .clone()
                .route_message(fx.msg("hack-attempt", "Hello")),
        )
        .await
        .unwrap_err();
        assert!(refused.message.contains("Invalid agent ID format"));
    });
}
