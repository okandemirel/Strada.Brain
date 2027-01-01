//! The cases of `bootstrap-wiring.test.ts`, `bootstrap-wiring-authorization.test.ts` and
//! `shutdown-handlers.test.ts`, on the Rust wiring.

#![allow(clippy::unwrap_used)]

mod w10_boot2_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_app::core::bootstrap_wiring::message_handler::{RouteToAgent, Transcribe};
use sb_app::core::bootstrap_wiring::shutdown::{
    IncompleteTask, ShutdownOptions, ShutdownTaskStorage, Step, StepRun, StopServer, async_step,
    sync_step,
};
use sb_app::core::bootstrap_wiring::{
    BootstrapDisposables, MessageHandlerParts, RouteRouter, Routing, SessionCleaner,
    create_shutdown_handler, generate_session_id, setup_cleanup, wire_message_handler,
};
use sb_app::core::channel_activity_registry::ChannelActivityRegistry;
use sb_app::core::shutdown_handlers::{
    Failure, ProcEvent, ProcListener, ShutdownHandlerOptions, ShutdownLog, ShutdownOut,
    ShutdownProcess, is_shutdown_ipc_message, setup_shutdown_handlers,
};
use sb_contracts::core::bootstrap_disposables::BootstrapDisposables as _;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::parse;
use sb_log::logger::Meta;
use sb_rt::{Task, TimerHandle, set_immediate, sleep, start, use_virtual_time, yield_now};
use w10_boot2_support::*;

// ---------------------------------------------------------------------------
// createShutdownHandler
// ---------------------------------------------------------------------------

type Order = Rc<RefCell<Vec<String>>>;

fn note(order: &Order, what: &str) -> Step {
    let (order, what) = (order.clone(), what.to_owned());
    sync_step(move || {
        order.borrow_mut().push(what.clone());
        Ok(())
    })
}

/// `async stop()` of a server.
fn stop(order: &Order, what: &str) -> StopServer {
    let (order, what) = (order.clone(), what.to_owned());
    Box::new(move || {
        order.borrow_mut().push(what.clone());
        start(async { Ok(()) })
    })
}

#[derive(Default)]
struct Storage {
    calls: Order,
}

impl ShutdownTaskStorage for Storage {
    fn load_incomplete(&self) -> Result<Vec<IncompleteTask>, String> {
        Ok(vec![IncompleteTask {
            id: "task_shutdown123".to_owned(),
            status: "executing".to_owned(),
        }])
    }

    fn update_error(&self, id: &str, reason: &JsString) -> Result<(), String> {
        let line = format!("updateError:{id}:{}", reason.to_string_lossy());
        self.calls.borrow_mut().push(line);
        Ok(())
    }

    fn close(&self) -> Result<(), String> {
        self.calls.borrow_mut().push("close".to_owned());
        Ok(())
    }
}

async fn shut_down(options: ShutdownOptions) {
    let handler = create_shutdown_handler(options, Rc::new(|_| panic!("exit"))).unwrap();
    handler().await.unwrap();
}

fn options(order: &Order) -> ShutdownOptions {
    ShutdownOptions::new(note(order, "channel.disconnect"))
}

#[test]
fn persists_active_task_failures_before_closing_storage() {
    run(async {
        let order = Order::default();
        let storage = Rc::new(Storage::default());
        let mut o = options(&order);
        let seen = order.clone();
        o.task_manager = Some(Box::new(move |reason| {
            seen.borrow_mut()
                .push(format!("fail:{}", reason.to_string_lossy()));
            Ok(())
        }));
        o.task_storage = Some(storage.clone());
        shut_down(o).await;
        assert_eq!(
            order.borrow()[0],
            "fail:Task interrupted by system shutdown. Resume is available after restart."
        );
        assert_eq!(*storage.calls.borrow(), ["close"]);
    });
}

#[test]
fn stops_the_guardian_and_the_campaign_before_the_executor_and_task_failures() {
    run(async {
        let order = Order::default();
        let mut o = options(&order);
        o.real_tree_guardian = Some(note(&order, "guardian.stop"));
        o.campaign_manager = Some(note(&order, "campaign.dispose"));
        let seen = order.clone();
        o.background_executor = Some(async_step(move || {
            seen.borrow_mut().push("executor.shutdown".to_owned());
            async { Ok(()) }
        }));
        let seen = order.clone();
        o.task_manager = Some(Box::new(move |_| {
            seen.borrow_mut().push("tasks.fail".to_owned());
            Ok(())
        }));
        shut_down(o).await;
        assert_eq!(
            order.borrow()[..4],
            [
                "guardian.stop",
                "campaign.dispose",
                "executor.shutdown",
                "tasks.fail"
            ]
        );
    });
}

#[test]
fn falls_back_to_task_storage_when_the_task_manager_is_absent() {
    run(async {
        let order = Order::default();
        let storage = Rc::new(Storage::default());
        let mut o = options(&order);
        o.task_storage = Some(storage.clone());
        shut_down(o).await;
        let calls = storage.calls.borrow();
        assert!(calls[0].starts_with("updateError:task_shutdown123:"));
        assert!(calls[0].contains("shutdown"));
    });
}

#[test]
fn disconnects_the_channel_on_shutdown() {
    run(async {
        let order = Order::default();
        shut_down(options(&order)).await;
        assert_eq!(*order.borrow(), ["channel.disconnect"]);
    });
}

/// Each optional collaborator is stopped once when it is there.
#[test]
fn stops_every_collaborator_that_is_present_once_each() {
    run(async {
        let order = Order::default();
        let mut o = options(&order);
        o.dashboard = Some(note(&order, "dashboard"));
        o.memory_manager = Some(note(&order, "memoryManager"));
        o.learning_pipeline = Some(note(&order, "learningPipeline"));
        o.auto_updater = Some(note(&order, "autoUpdater"));
        o.soul_loader = Some(note(&order, "soulLoader"));
        o.daemon_storage = Some(note(&order, "daemonStorage"));
        o.framework_sync_pipeline = Some(note(&order, "frameworkSyncPipeline"));
        o.framework_store = Some(note(&order, "frameworkStore"));
        o.has_stoppable_servers = true;
        o.stoppable_servers = vec![stop(&order, "server1"), stop(&order, "server2")];
        shut_down(o).await;
        let order = order.borrow();
        for name in [
            "dashboard",
            "memoryManager",
            "learningPipeline",
            "autoUpdater",
            "soulLoader",
            "daemonStorage",
            "frameworkSyncPipeline",
            "frameworkStore",
            "server1",
            "server2",
        ] {
            assert_eq!(order.iter().filter(|n| *n == name).count(), 1, "{name}");
        }
    });
}

#[test]
fn waits_for_the_root_orchestrators_session_writes_before_closing_the_memory() {
    run(async {
        let order = Order::default();
        let mut o = options(&order);
        let seen = order.clone();
        o.orchestrator = Some(async_step(move || {
            let seen = seen.clone();
            async move {
                sleep(5.0).await;
                seen.borrow_mut().push("session writes landed".to_owned());
                Ok(())
            }
        }));
        o.memory_manager = Some(note(&order, "memory.shutdown"));
        shut_down(o).await;
        assert_eq!(
            order.borrow()[..2],
            ["session writes landed", "memory.shutdown"]
        );
    });
}

#[test]
fn drains_the_event_bus_and_the_learning_queue_before_stopping_the_pipeline() {
    run(async {
        let order = Order::default();
        let mut o = options(&order);
        o.learning_pipeline = Some(note(&order, "learningPipeline"));
        o.event_bus = Some(note(&order, "eventBus"));
        o.learning_queue = Some(note(&order, "learningQueue"));
        o.has_stoppable_servers = true;
        o.stoppable_servers = vec![stop(&order, "stoppableServers")];
        shut_down(o).await;
        assert_eq!(
            order.borrow()[..4],
            [
                "stoppableServers",
                "eventBus",
                "learningQueue",
                "learningPipeline"
            ]
        );
    });
}

#[test]
fn persists_the_embedding_cache_after_rag_and_memory_shut_down() {
    run(async {
        let order = Order::default();
        let mut o = options(&order);
        o.cached_embedding_provider = Some(note(&order, "cachedEmbeddingProvider"));
        o.memory_manager = Some(note(&order, "memoryManager"));
        o.rag_pipeline = Some(note(&order, "ragPipeline"));
        shut_down(o).await;
        assert_eq!(
            order.borrow()[..3],
            ["ragPipeline", "memoryManager", "cachedEmbeddingProvider"]
        );
    });
}

#[test]
fn continues_remaining_cleanup_when_one_disposal_step_throws() {
    run(async {
        let order = Order::default();
        let mut o = options(&order);
        o.memory_manager = Some(async_step(|| async { Err("memory boom".to_owned()) }));
        o.daemon_storage = Some(note(&order, "daemonStorage"));
        shut_down(o).await;
        assert_eq!(*order.borrow(), ["daemonStorage", "channel.disconnect"]);
    });
}

#[test]
fn a_second_invocation_does_not_re_run_the_disposers() {
    run(async {
        let order = Order::default();
        let mut o = options(&order);
        o.memory_manager = Some(note(&order, "memoryManager"));
        let handler = create_shutdown_handler(o, Rc::new(|_| {})).unwrap();
        handler().await.unwrap();
        handler().await.unwrap();
        assert_eq!(*order.borrow(), ["memoryManager", "channel.disconnect"]);
    });
}

/// The one time limit: a step that never answers ends the process.
#[test]
fn a_shutdown_past_the_time_limit_exits_with_code_1() {
    run(async {
        use_virtual_time();
        let order = Order::default();
        let mut o = options(&order);
        o.memory_manager = Some(async_step(std::future::pending::<Result<(), String>>));
        let exits: Rc<RefCell<Vec<i32>>> = Rc::default();
        let seen = exits.clone();
        let handler =
            create_shutdown_handler(o, Rc::new(move |code| seen.borrow_mut().push(code))).unwrap();
        let task = handler();
        sleep(59_999.0).await;
        assert!(exits.borrow().is_empty());
        let outcome = task.await;
        assert_eq!(*exits.borrow(), [1]);
        assert!(outcome.is_err());
    });
}

// ---------------------------------------------------------------------------
// BootstrapDisposables
// ---------------------------------------------------------------------------

fn disposer(
    ran: &Order,
    name: &'static str,
    fail: Option<&'static str>,
) -> Box<dyn FnOnce() -> Task<Result<(), String>>> {
    let ran = ran.clone();
    Box::new(move || {
        ran.borrow_mut().push(name.to_owned());
        let task = Task::pending();
        task.settle(match fail {
            Some(e) => Err(e.to_owned()),
            None => Ok(()),
        });
        task
    })
}

#[test]
fn disposables_start_empty_and_track_pushes() {
    let ran = Order::default();
    let d = BootstrapDisposables::new();
    assert_eq!(d.size(), 0);
    d.push("a", disposer(&ran, "a", None));
    d.push("b", disposer(&ran, "b", None));
    assert_eq!(d.size(), 2);
}

#[test]
fn disposables_run_newest_first_isolate_failures_and_are_idempotent() {
    run(async {
        let ran = Order::default();
        let d = BootstrapDisposables::new();
        d.teardown().await;
        d.push("first", disposer(&ran, "first", None));
        d.push("boom", disposer(&ran, "boom", Some("dispose failed")));
        d.push("third", disposer(&ran, "third", None));
        d.teardown().await;
        d.teardown().await;
        assert_eq!(*ran.borrow(), ["third", "boom", "first"]);
        assert_eq!(d.size(), 0);
    });
}

#[test]
fn disposables_await_async_disposers_before_resolving() {
    run(async {
        let done: Order = Order::default();
        let d = BootstrapDisposables::new();
        let seen = done.clone();
        d.push(
            "async",
            Box::new(move || {
                start(async move {
                    sleep(5.0).await;
                    seen.borrow_mut().push("done".to_owned());
                    Ok(())
                })
            }),
        );
        d.teardown().await;
        assert_eq!(*done.borrow(), ["done"]);
    });
}

// ---------------------------------------------------------------------------
// wireMessageHandler
// ---------------------------------------------------------------------------

struct Wired {
    channel: Rc<FakeChannel>,
    router: Rc<FakeRouter>,
    pipeline: Rc<FakePipeline>,
    calls: Calls,
}

struct Setup {
    calls: Calls,
    router: Rc<FakeRouter>,
    parts: MessageHandlerParts,
    pipeline: Rc<FakePipeline>,
}

fn setup(router: FakeRouter) -> Setup {
    let calls: Calls = router.calls.clone();
    let orchestrator = Rc::new(FakeOrchestrator {
        calls: calls.clone(),
    });
    let router = Rc::new(router);
    let pipeline = Rc::new(FakePipeline::default());
    let parts = MessageHandlerParts {
        routing: Routing::Single(Rc::new(router.clone_handle())),
        transcribe: pass_through(),
        orchestrator: orchestrator.clone(),
        learning_pipeline: Some(Rc::new(Pipeline(pipeline.clone()))),
        project_path: "/tmp".to_owned(),
        identity_manager: None,
        heartbeat_loop: None,
        activity_registry: None,
        channel_type: None,
        notification_router: None,
        digest_reporter: None,
        dev_knowledge_note_writer: None,
    };
    Setup {
        calls,
        router,
        parts,
        pipeline,
    }
}

/// The fake router behind the handle a `Routing` holds.
trait CloneHandle {
    fn clone_handle(&self) -> Handle;
}

struct Handle(Rc<FakeRouter>);

impl CloneHandle for Rc<FakeRouter> {
    fn clone_handle(&self) -> Handle {
        Handle(self.clone())
    }
}

impl RouteRouter for Handle {
    fn route(
        &self,
        msg: sb_contracts::channels::channel_messages_interface::IncomingMessage,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        self.0.route(msg)
    }

    fn pre_route(
        &self,
        msg: sb_contracts::channels::channel_messages_interface::IncomingMessage,
    ) -> LocalFuture<'static, Result<bool, AppError>> {
        self.0.pre_route(msg)
    }
}

fn wire(setup: Setup) -> Wired {
    let channel = Rc::new(FakeChannel {
        calls: setup.calls.clone(),
        ..FakeChannel::default()
    });
    wire_message_handler(channel.clone(), setup.parts);
    Wired {
        channel,
        router: setup.router,
        pipeline: setup.pipeline,
        calls: setup.calls,
    }
}

#[test]
fn registers_routes_and_tracks_a_message() {
    run(async {
        let wired = wire(setup(FakeRouter::default()));
        assert_eq!(wired.channel.handlers.borrow().len(), 1);
        wired.channel.emit(message("c1", "u1", "hi")).await.unwrap();
        assert_eq!(
            *wired.calls.borrow(),
            ["seed:c1:0", "context:c1", "route:c1:hi", "replay:c1"]
        );
        assert_eq!(
            *wired.pipeline.recorded.borrow(),
            [(Some("c1".to_owned()), "hi".to_owned(), true)]
        );
    });
}

#[test]
fn records_activity_signals_the_heartbeat_and_binds_the_chat() {
    run(async {
        let mut s = setup(FakeRouter::default());
        let registry = Rc::new(ChannelActivityRegistry::new(None, None, None));
        s.parts.activity_registry = Some(registry.clone());
        s.parts.channel_type = Some("web".to_owned());
        s.parts.heartbeat_loop = Some(Rc::new(Recorder(s.calls.clone())));
        s.parts.notification_router = Some(Rc::new(Bound("notify", s.calls.clone())));
        s.parts.digest_reporter = Some(Rc::new(Bound("digest", s.calls.clone())));
        let wired = wire(s);
        wired.channel.emit(message("c1", "u1", "hi")).await.unwrap();
        assert_eq!(registry.get_active_chat_ids(None).len(), 1);
        assert_eq!(
            wired.calls.borrow()[..3],
            ["notify:c1", "digest:c1", "heartbeat:c1"]
        );
        assert_eq!(
            wired
                .calls
                .borrow()
                .iter()
                .filter(|c| c.starts_with("heartbeat"))
                .count(),
            1
        );
    });
}

#[test]
fn does_not_bind_chat_delivery_when_the_message_has_no_chat_id() {
    run(async {
        let mut s = setup(FakeRouter::default());
        s.parts.notification_router = Some(Rc::new(Bound("notify", s.calls.clone())));
        s.parts.digest_reporter = Some(Rc::new(Bound("digest", s.calls.clone())));
        let wired = wire(s);
        wired.channel.emit(message("", "u1", "hi")).await.unwrap();
        assert!(
            !wired
                .calls
                .borrow()
                .iter()
                .any(|c| c.starts_with("notify") || c.starts_with("digest"))
        );
    });
}

#[test]
fn marks_the_task_as_failed_when_routing_throws() {
    run(async {
        let wired = wire(setup(FakeRouter::default()));
        *wired.router.fail.borrow_mut() = Some("boom".to_owned());
        let error = wired
            .channel
            .emit(message("c1", "u1", "hi"))
            .await
            .unwrap_err();
        assert_eq!(error.message, "boom");
        assert!(!wired.pipeline.recorded.borrow()[0].2);
    });
}

#[test]
fn every_message_has_its_own_planner_so_overlapping_chats_keep_their_record() {
    run(async {
        let gate = Task::pending();
        let router = FakeRouter::default();
        router
            .gates
            .borrow_mut()
            .push(("chat-A".to_owned(), gate.clone()));
        let wired = wire(setup(router));
        let a = start(
            wired
                .channel
                .emit(message("chat-A", "u1", "build the level")),
        );
        set_immediate().await;
        wired
            .channel
            .emit(message("chat-B", "u2", "fix the menu"))
            .await
            .unwrap();
        gate.settle(());
        a.await.unwrap();
        let mut recorded = wired.pipeline.recorded.borrow().clone();
        recorded.sort();
        assert_eq!(
            recorded,
            [
                (
                    Some("chat-A".to_owned()),
                    "build the level".to_owned(),
                    true
                ),
                (Some("chat-B".to_owned()), "fix the menu".to_owned(), true),
            ]
        );
    });
}

#[test]
fn a_dropped_message_warns_its_chat_and_is_not_routed() {
    run(async {
        for (warning, expected) in [
            (Some("too long"), vec!["sendText:c1:too long"]),
            (None, vec![]),
        ] {
            let mut s = setup(FakeRouter::default());
            s.parts.transcribe = drop_with_warning(warning) as Transcribe;
            let wired = wire(s);
            wired.channel.emit(message("c1", "u1", "hi")).await.unwrap();
            assert_eq!(*wired.calls.borrow(), expected);
        }
    });
}

/// The path the user named is remembered before the message is routed, on both paths
/// (`bootstrap-wiring-authorization.test.ts`).
#[test]
fn the_named_paths_are_remembered_before_routing() {
    run(async {
        let request = "Summarise the brief at /srv/inbox/orchard-irrigation-brief.pdf now.";
        let wired = wire(setup(FakeRouter::default()));
        wired
            .channel
            .emit(message("c1", "u1", request))
            .await
            .unwrap();
        let calls = wired.calls.borrow().clone();
        let seeded = calls.iter().position(|c| c == "seed:c1:1").unwrap();
        let routed = calls.iter().position(|c| c.starts_with("route:")).unwrap();
        assert!(seeded < routed);
    });
}

fn agents(router: &Rc<FakeRouter>, calls: &Calls) -> Routing {
    let calls = calls.clone();
    let route: RouteToAgent = Rc::new(move |msg| {
        calls.borrow_mut().push(format!("agent:{}", msg.chat_id));
        Box::pin(async { Ok(()) })
    });
    Routing::Agents {
        router: Rc::new(router.clone_handle()),
        route,
    }
}

#[test]
fn the_multi_agent_path_seeds_first_and_asks_the_router_before_the_agent() {
    run(async {
        let mut s = setup(FakeRouter::default());
        s.parts.routing = agents(&s.router, &s.calls);
        s.parts.heartbeat_loop = Some(Rc::new(Recorder(s.calls.clone())));
        // The single path records activity only for a named channel; this one always.
        let registry = Rc::new(ChannelActivityRegistry::new(None, None, None));
        s.parts.activity_registry = Some(registry.clone());
        s.parts.channel_type = Some(String::new());
        let wired = wire(s);
        wired.channel.emit(message("c1", "u1", "hi")).await.unwrap();
        assert_eq!(
            *wired.calls.borrow(),
            [
                "seed:c1:0",
                "heartbeat:c1",
                "preRoute:c1",
                "context:c1",
                "agent:c1",
                "replay:c1"
            ]
        );
        assert_eq!(registry.get_active_chat_ids(None).len(), 1);
    });
}

#[test]
fn a_message_the_router_takes_reaches_no_agent_and_records_no_task() {
    run(async {
        let router = FakeRouter {
            pre_routed: true,
            ..FakeRouter::default()
        };
        let mut s = setup(router);
        s.parts.routing = agents(&s.router, &s.calls);
        let wired = wire(s);
        wired
            .channel
            .emit(message("c1", "u1", "status"))
            .await
            .unwrap();
        assert_eq!(*wired.calls.borrow(), ["seed:c1:0", "preRoute:c1"]);
        assert!(wired.pipeline.recorded.borrow().is_empty());
    });
}

// ---------------------------------------------------------------------------
// setupCleanup, generateSessionId
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Cleaner(RefCell<u32>);

impl SessionCleaner for Cleaner {
    fn cleanup_sessions(&self) -> Result<(), AppError> {
        *self.0.borrow_mut() += 1;
        Ok(())
    }
}

#[test]
fn cleanup_sessions_runs_periodically_until_cleared() {
    run(async {
        use_virtual_time();
        let cleaner = Rc::new(Cleaner::default());
        let timer: TimerHandle = setup_cleanup(cleaner.clone());
        sleep(1_800_001.0).await;
        assert_eq!(*cleaner.0.borrow(), 1);
        timer.clear();
        sleep(1_800_001.0).await;
        assert_eq!(*cleaner.0.borrow(), 1);
    });
}

#[test]
fn generate_session_id_gives_unique_version_4_uuids() {
    let ids: std::collections::HashSet<String> =
        (0..100).map(|_| generate_session_id().unwrap()).collect();
    assert_eq!(ids.len(), 100);
    for id in &ids {
        let groups: Vec<&str> = id.split('-').collect();
        assert_eq!(
            groups.iter().map(|g| g.chars().count()).collect::<Vec<_>>(),
            [8, 4, 4, 4, 12]
        );
        assert!(
            id.chars()
                .all(|c| c == '-' || c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        assert!(groups[2].starts_with('4') && groups[3].starts_with(['8', '9', 'a', 'b']));
    }
}

// ---------------------------------------------------------------------------
// setupShutdownHandlers
// ---------------------------------------------------------------------------

#[derive(Default)]
struct FakeProcess {
    listeners: RefCell<Vec<(&'static str, ProcListener)>>,
    exits: RefCell<Vec<i32>>,
}

impl FakeProcess {
    fn emit(&self, event: &str, payload: ProcEvent) {
        let heard: Vec<ProcListener> = self
            .listeners
            .borrow()
            .iter()
            .filter(|(name, _)| *name == event)
            .map(|(_, l)| l.clone())
            .collect();
        for listener in heard {
            listener(payload.clone());
        }
    }
}

impl ShutdownProcess for FakeProcess {
    fn on(&self, event: &'static str, listener: ProcListener) {
        self.listeners.borrow_mut().push((event, listener));
    }

    fn exit(&self, code: i32) {
        self.exits.borrow_mut().push(code);
    }
}

#[derive(Default)]
struct Logged(RefCell<Vec<(String, Option<Meta>)>>);

impl ShutdownLog for Logged {
    fn error(&self, message: &str, meta: Option<Meta>) {
        self.0.borrow_mut().push((message.to_owned(), meta));
    }
}

#[derive(Default)]
struct Out(RefCell<Vec<String>>);

impl ShutdownOut for Out {
    fn log(&self, line: &str) {
        self.0.borrow_mut().push(line.to_owned());
    }

    fn error(&self, line: &str) {
        self.0.borrow_mut().push(line.to_owned());
    }
}

struct Installed {
    proc: Rc<FakeProcess>,
    logged: Rc<Logged>,
    out: Rc<Out>,
    stops: Rc<RefCell<u32>>,
    afters: Rc<RefCell<u32>>,
}

fn install(done: Task<Result<(), Failure>>) -> Installed {
    let proc = Rc::new(FakeProcess::default());
    let logged = Rc::new(Logged::default());
    let out = Rc::new(Out::default());
    let stops = Rc::new(RefCell::new(0));
    let afters = Rc::new(RefCell::new(0));
    let (stop_count, after_count) = (stops.clone(), afters.clone());
    setup_shutdown_handlers(ShutdownHandlerOptions {
        shutdown: Rc::new(move || {
            *stop_count.borrow_mut() += 1;
            done.clone()
        }),
        after_shutdown: Some(Rc::new(move || {
            *after_count.borrow_mut() += 1;
            let task = Task::pending();
            task.settle(Ok(()));
            task
        })),
        proc: proc.clone(),
        log: Some(logged.clone()),
        out: out.clone(),
    });
    Installed {
        proc,
        logged,
        out,
        stops,
        afters,
    }
}

fn boom(message: &str) -> ProcEvent {
    ProcEvent::Failure(Failure::Error {
        message: message.to_owned(),
        stack: None,
    })
}

async fn settle() {
    for _ in 0..3 {
        set_immediate().await;
    }
}

#[test]
fn a_rejection_storms_shutdown_is_not_cut_short_by_the_rejections_that_follow() {
    run(async {
        let gate = Task::pending();
        let i = install(gate.clone());
        for n in 0..20 {
            i.proc
                .emit("unhandledRejection", boom(&format!("boom {n}")));
        }
        assert_eq!(*i.stops.borrow(), 1);
        i.proc.emit("unhandledRejection", boom("boom 21"));
        i.proc
            .emit("uncaughtException", boom("thrown while draining"));
        settle().await;
        assert!(i.proc.exits.borrow().is_empty());
        gate.settle(Ok(()));
        settle().await;
        assert_eq!(*i.afters.borrow(), 1);
        assert_eq!(*i.proc.exits.borrow(), [1]);
        assert!(i.out.0.borrow().contains(
            &"Unhandled-rejection storm detected — shutting down before the log floods.".to_owned()
        ));
    });
}

#[test]
fn a_second_stop_signal_still_forces_the_exit() {
    run(async {
        let i = install(Task::pending());
        i.proc.emit("SIGTERM", ProcEvent::Signal);
        settle().await;
        assert!(i.proc.exits.borrow().is_empty());
        i.proc.emit("SIGINT", ProcEvent::Signal);
        settle().await;
        assert_eq!(*i.proc.exits.borrow(), [1]);
        assert_eq!(
            *i.out.0.borrow(),
            [
                "\nReceived SIGTERM, shutting down gracefully...",
                "Force shutdown..."
            ]
        );
    });
}

#[test]
fn a_stop_signal_during_a_crash_path_shutdown_still_forces_the_exit() {
    run(async {
        let i = install(Task::pending());
        i.proc.emit("uncaughtException", boom("corrupt"));
        settle().await;
        i.proc.emit("SIGTERM", ProcEvent::Signal);
        settle().await;
        assert_eq!(*i.proc.exits.borrow(), [1]);
    });
}

#[test]
fn reports_each_rejection_once_with_secrets_redacted() {
    run(async {
        let i = install(Task::pending());
        let secret = format!(
            "{}{}",
            "sk-ant-api03-", "CANARYSECRETVALUE1234567890abcdefXYZ"
        );
        i.proc.emit(
            "unhandledRejection",
            boom(&format!("provider rejected key {secret}")),
        );
        let logged = i.logged.0.borrow();
        assert_eq!(logged.len(), 1);
        let text = format!("{:?}", logged[0]);
        assert!(text.contains("provider rejected key"));
        assert!(!text.contains("CANARYSECRETVALUE1234567890abcdefXYZ"));
    });
}

#[test]
fn a_failed_shutdown_reports_the_error_and_exits_1_without_the_after_step() {
    run(async {
        let done = Task::pending();
        done.settle(Err(Failure::Error {
            message: "no".to_owned(),
            stack: Some("Error: no\n    at x".to_owned()),
        }));
        let i = install(done);
        i.proc.emit("SIGHUP", ProcEvent::Signal);
        settle().await;
        assert_eq!(*i.afters.borrow(), 0);
        assert_eq!(*i.proc.exits.borrow(), [1]);
        assert_eq!(
            i.out.0.borrow()[1],
            "Error during shutdown: Error: no\n    at x"
        );
    });
}

#[test]
fn runs_the_graceful_shutdown_when_the_supervisor_asks_over_ipc() {
    run(async {
        let done = Task::pending();
        done.settle(Ok(()));
        let i = install(done);
        i.proc.emit(
            "message",
            ProcEvent::Message(parse(r#"{"type":"unrelated"}"#).unwrap()),
        );
        assert_eq!(*i.stops.borrow(), 0);
        i.proc.emit(
            "message",
            ProcEvent::Message(parse(r#"{"type":"strada:shutdown"}"#).unwrap()),
        );
        settle().await;
        assert_eq!(*i.stops.borrow(), 1);
        assert_eq!(*i.afters.borrow(), 1);
        assert_eq!(*i.proc.exits.borrow(), [0]);
        assert_eq!(
            i.out.0.borrow().last().map(String::as_str),
            Some("Shutdown complete.")
        );
        assert!(!is_shutdown_ipc_message(&parse("null").unwrap()));
        assert!(!is_shutdown_ipc_message(&parse("[]").unwrap()));
    });
}

/// The ticks at which the steps after each other begin, as Node has them: two for a step that
/// answers at once or hands on a settled promise, three for a list of servers (measured under Node 26).
#[test]
fn each_step_costs_the_ticks_of_its_promises() {
    run(async {
        let order = Order::default();
        let (ticks, seen) = (Rc::new(Cell::new(0)), Rc::new(RefCell::new(Vec::new())));
        let mut o = options(&order);
        let at = |promise: bool| -> Step {
            let (ticks, seen) = (ticks.clone(), seen.clone());
            Box::new(move || {
                seen.borrow_mut().push(ticks.get());
                match promise {
                    true => StepRun::Settling(start(async {})),
                    false => StepRun::Done(Ok(())),
                }
            })
        };
        o.campaign_manager = Some(at(true));
        o.background_executor = Some(at(false));
        o.has_stoppable_servers = true;
        let (now, stopped) = (ticks.clone(), seen.clone());
        o.stoppable_servers = vec![Box::new(move || {
            stopped.borrow_mut().push(now.get());
            start(async { Ok(()) })
        })];
        o.event_bus = Some(at(false));
        o.goal_storage = Some(at(false));
        let counting = ticks.clone();
        let counter = start(async move {
            for _ in 0..40 {
                yield_now().await;
                counting.set(counting.get() + 1);
            }
        });
        shut_down(o).await;
        counter.await;
        let seen = seen.borrow();
        let first = seen[0];
        let after: Vec<i32> = seen.iter().map(|tick| tick - first).collect();
        // The campaign, the executor, a server, the bus, the goals.
        assert_eq!(after, [0, 2, 4, 7, 9]);
    });
}
