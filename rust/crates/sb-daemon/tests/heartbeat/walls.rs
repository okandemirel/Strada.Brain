//! The provider chain, the unified budget's walls, the warning and consolidation.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_budget::budget::budget_types::BudgetSource;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::config::subsystem_config_types::{
    NotificationConfig, QuietHoursConfig, UrgencyLevel,
};
use sb_contracts::daemon::daemon_events::DaemonEvent;
use sb_contracts::{AppError, LocalFuture};
use sb_daemon::daemon::heartbeat_loop::{
    ConsolidationCycle, ConsolidationEngine, HeartbeatLoop, TriggerFireGate, TriggerFireOutcome,
};
use sb_daemon::daemon::reporting::notification_router::{
    NotificationRouter, NotificationRouterDeps,
};
use sb_js::JsString;
use sb_providers::agents::providers::provider_health::SuccessKind;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_replay::TempDir;
use sb_rt::{AbortSignal, Bus, Emit};

use super::support::*;
use crate::common::world::flush;
use crate::triggers_b::world;

/// `tick()` of the provider cases.
async fn chain_tick(rig: &Rig) {
    rig.trigger("t1", true);
    let heartbeat = rig.started();
    advance(INTERVAL_MS + 10.0).await;
    heartbeat.stop().unwrap();
    assert_eq!(rig.events.named("daemon:tick").len(), 1);
}

#[test]
fn fires_nothing_while_every_provider_of_the_chain_is_cooling() {
    world(async {
        let rig = Rig::new();
        rig.health
            .record_quota_exhausted("opencode", "usage quota exhausted (resets in ~2h)");
        assert!(rig.health.are_all_unavailable());

        chain_tick(&rig).await;

        assert_eq!(rig.submitted(), 0);
    });
}

#[test]
fn fires_again_as_soon_as_one_provider_is_usable() {
    world(async {
        let rig = Rig::new();
        rig.health
            .record_quota_exhausted("opencode", "usage quota exhausted (resets in ~2h)");
        // A second account that failed once and answered since.
        rig.health.record_failure("opencode2", "a blip");
        rig.health.record_success("opencode2", SuccessKind::Real);
        assert!(!rig.health.are_all_unavailable());

        chain_tick(&rig).await;

        assert_eq!(rig.submitted(), 1);
    });
}

const SUB_LIMIT: Option<&str> = Some("unified:daemon-sublimit");

#[test]
fn skips_every_trigger_once_daemon_spend_reaches_the_daemon_sub_limit() {
    world(async {
        let rig = Rig::new();
        let manager = unified();
        daemon_sub_limit(&manager, 5.0);
        spend(&manager, 6.0, BudgetSource::Daemon, None);
        // The global wall is NOT what stops it.
        assert!(!manager.is_global_exceeded(Default::default()).unwrap());

        let heartbeat = rig.heartbeat();
        heartbeat.set_unified_budget_manager(manager);
        rig.trigger("t1", true);
        heartbeat.start().unwrap();
        advance(INTERVAL_MS + 10.0).await;

        assert_eq!(rig.submitted(), 0);
        assert!(
            rig.events
                .exceeded()
                .contains(&(SUB_LIMIT.map(str::to_owned), 6.0, 5.0))
        );
        heartbeat.stop().unwrap();
    });
}

#[test]
fn still_dispatches_when_daemon_spend_is_under_the_sub_limit() {
    world(async {
        let rig = Rig::new();
        let manager = unified();
        daemon_sub_limit(&manager, 5.0);
        spend(&manager, 1.0, BudgetSource::Daemon, None);
        // Other sources do not count against the daemon.
        spend(&manager, 10.0, BudgetSource::Agent, Some("a1"));

        let heartbeat = rig.heartbeat();
        heartbeat.set_unified_budget_manager(manager);
        rig.trigger("t1", true);
        heartbeat.start().unwrap();
        advance(INTERVAL_MS + 10.0).await;

        assert_eq!(rig.submitted(), 1);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn emits_the_sub_limit_breach_once_not_on_every_tick_while_spend_stays_over() {
    world(async {
        let rig = Rig::new();
        let manager = unified();
        daemon_sub_limit(&manager, 5.0);
        spend(&manager, 6.0, BudgetSource::Daemon, None);

        let heartbeat = rig.heartbeat();
        heartbeat.set_unified_budget_manager(manager.clone());
        rig.trigger("t1", true);
        heartbeat.start().unwrap();

        heartbeat.clone().tick().await.unwrap();
        heartbeat.clone().tick().await.unwrap();

        let breaches = || {
            let mut all = rig.events.exceeded();
            all.retain(|(source, _, _)| source.as_deref() == SUB_LIMIT);
            all
        };
        assert_eq!(breaches().len(), 1);
        assert_eq!(rig.submitted(), 0);

        // Raised: spend is under again, the daemon dispatches, and the latch re-arms.
        daemon_sub_limit(&manager, 100.0);
        heartbeat.clone().tick().await.unwrap();
        assert_eq!(breaches().len(), 1);
        assert_eq!(rig.submitted(), 1);

        // A fresh breach after the drop must be announced.
        daemon_sub_limit(&manager, 5.0);
        heartbeat.clone().tick().await.unwrap();
        assert_eq!(breaches().len(), 2);
        assert_eq!((breaches()[1].1, breaches()[1].2), (6.0, 5.0));
        heartbeat.stop().unwrap();
    });
}

/// A chat channel that takes what it is sent.
struct Chat;

impl IChannelSender for Chat {
    fn send_text<'a, 'b, 'c, 'd>(
        &'a self,
        _: &'b str,
        _: &'c JsString,
    ) -> LocalFuture<'d, Result<(), AppError>>
    where
        'a: 'd,
        'b: 'd,
        'c: 'd,
        Self: 'd,
    {
        Box::pin(std::future::ready(Ok(())))
    }

    fn send_markdown<'a, 'b, 'c, 'd>(
        &'a self,
        _: &'b str,
        _: &'c JsString,
        _: Option<SendMarkdownOptions>,
    ) -> LocalFuture<'d, Result<(), AppError>>
    where
        'a: 'd,
        'b: 'd,
        'c: 'd,
        Self: 'd,
    {
        Box::pin(std::future::ready(Ok(())))
    }
}

/// The loop's events go to what records them and on to the router's bus.
struct Tee {
    events: Rc<Events>,
    bus: Bus<DaemonEvent>,
}

impl Emit<DaemonEvent> for Tee {
    fn emit(&self, event: &DaemonEvent) {
        self.events.emit(event);
        self.bus.emit(event);
    }
}

/// The `beforeEach` of the global wall cases: a real router over its own storage.
struct Wall {
    rig: Rig,
    bus: Bus<DaemonEvent>,
    router: NotificationRouter,
    notifications: Rc<DaemonStorage>,
    _dir: TempDir,
}

impl Wall {
    fn new() -> Wall {
        let rig = Rig::new();
        let dir = TempDir::new().unwrap();
        let notifications = new_storage(&dir);
        let bus: Bus<DaemonEvent> = Bus::new(|_| panic!("a listener failed"), sb_rt::date_now);
        let chat_and_dashboard = vec!["chat".to_owned(), "dashboard".to_owned()];
        let dashboard = vec!["dashboard".to_owned()];
        let router = NotificationRouter::new(NotificationRouterDeps {
            config: NotificationConfig {
                min_level: UrgencyLevel::Low,
                routing: vec![
                    (UrgencyLevel::Silent, dashboard.clone()),
                    (UrgencyLevel::Low, dashboard.clone()),
                    (UrgencyLevel::Medium, dashboard),
                    (UrgencyLevel::High, chat_and_dashboard.clone()),
                    (UrgencyLevel::Critical, chat_and_dashboard),
                ],
                grouping_window_ms: 30_000.0,
            },
            quiet_hours_config: QuietHoursConfig {
                enabled: false,
                start_hour: 22.0,
                end_hour: 8.0,
                timezone: "UTC".to_owned(),
                buffer_max: 100.0,
            },
            event_bus: bus.clone(),
            storage: notifications.clone(),
            channel_sender: Some(Rc::new(Chat)),
            channel_name: None,
            chat_id: Some("operator".to_owned()),
        })
        .unwrap();
        router.start();
        rig.trigger("t1", true);
        Wall {
            rig,
            bus,
            router,
            notifications,
            _dir: dir,
        }
    }

    fn heartbeat(&self) -> HeartbeatLoop {
        let mut parts = self.rig.parts();
        parts.event_bus = Rc::new(Tee {
            events: self.rig.events.clone(),
            bus: self.bus.clone(),
        });
        HeartbeatLoop::new(parts)
    }

    /// The history, once the router has written one.
    async fn delivered(&self) -> Vec<String> {
        for _ in 0..50 {
            let history = self
                .notifications
                .get_notification_history(10.0, None)
                .unwrap();
            if !history.is_empty() {
                return history
                    .into_iter()
                    .map(|entry| entry.message.to_string_lossy())
                    .collect();
            }
            advance(10.0).await;
        }
        Vec::new()
    }
}

const UNIFIED: Option<&str> = Some("unified");

fn wall_of(used_usd: f64, limit_usd: f64) -> (Option<String>, f64, f64) {
    (UNIFIED.map(str::to_owned), used_usd, limit_usd)
}

#[test]
fn notifies_with_the_amounts_and_emits_once_while_spend_stays_over_then_re_arms() {
    world(async {
        let wall = Wall::new();
        let manager = unified();
        daily_limit(&manager, 5.0);
        spend(&manager, 6.0, BudgetSource::Chat, None);
        assert!(manager.is_global_exceeded(Default::default()).unwrap());
        let heartbeat = wall.heartbeat();
        heartbeat.set_unified_budget_manager(manager.clone());
        heartbeat.start().unwrap();

        heartbeat.clone().tick().await.unwrap();
        heartbeat.clone().tick().await.unwrap();

        assert_eq!(wall.rig.submitted(), 0);
        assert_eq!(wall.rig.events.exceeded(), [wall_of(6.0, 5.0)]);
        assert!(
            wall.delivered()
                .await
                .contains(&"Budget exhausted: $6.00 / $5.00".to_owned())
        );

        // The operator raises the limit: the daemon dispatches and the latch re-arms.
        daily_limit(&manager, 100.0);
        heartbeat.clone().tick().await.unwrap();
        assert_eq!(wall.rig.submitted(), 1);
        daily_limit(&manager, 5.0);
        heartbeat.clone().tick().await.unwrap();
        assert_eq!(wall.rig.events.exceeded().len(), 2);
        heartbeat.stop().unwrap();
        wall.router.stop();
    });
}

#[test]
fn reports_the_monthly_walls_amounts_when_the_monthly_limit_is_the_one_reached() {
    world(async {
        let wall = Wall::new();
        let manager = unified();
        manager
            .update_config(
                &sb_budget::budget::budget_config_store::BudgetConfigUpdate {
                    monthly_limit_usd: Some(20.0),
                    ..Default::default()
                },
            )
            .unwrap();
        spend(&manager, 25.0, BudgetSource::Agent, Some("a1"));
        let heartbeat = wall.heartbeat();
        heartbeat.set_unified_budget_manager(manager);
        heartbeat.start().unwrap();

        let outcome = heartbeat.fire_now("t1", None).unwrap();

        let TriggerFireOutcome::Refused { gate, reason } = outcome else {
            panic!("not refused: {outcome:?}");
        };
        assert_eq!(gate, TriggerFireGate::BudgetExceeded);
        assert!(reason.contains("monthly"), "{reason}");
        assert_eq!(
            wall.rig.events.exceeded().first(),
            Some(&wall_of(25.0, 20.0))
        );
        assert!(
            wall.delivered()
                .await
                .contains(&"Budget exhausted: $25.00 / $20.00".to_owned())
        );
        heartbeat.stop().unwrap();
        wall.router.stop();
    });
}

#[test]
fn gives_the_per_trigger_fallback_the_walls_amounts_too() {
    world(async {
        let mut wall = Wall::new();
        wall.rig.config.budget.daily_budget_usd = None;
        wall.rig.money.used_usd.set(0.5);
        let manager = unified();
        daily_limit(&manager, 5.0);
        // The tick's own gate reads the wall as clear; the spend crosses it before the
        // trigger's budget check, while the tick asks for the daemon's usage.
        let mid_tick = manager.clone();
        *wall.rig.money.on_read.borrow_mut() = Some(Box::new(move || {
            spend(&mid_tick, 6.0, BudgetSource::Chat, None);
        }));
        let heartbeat = wall.heartbeat();
        heartbeat.set_unified_budget_manager(manager);
        heartbeat.start().unwrap();

        heartbeat.clone().tick().await.unwrap();
        // The next tick's gate sees the same wall: one crossing, one notice.
        heartbeat.clone().tick().await.unwrap();
        heartbeat.stop().unwrap();

        assert_eq!(wall.rig.submitted(), 0);
        assert_eq!(wall.rig.events.exceeded(), [wall_of(6.0, 5.0)]);
        assert!(
            wall.delivered()
                .await
                .contains(&"Budget exhausted: $6.00 / $5.00".to_owned())
        );
        wall.router.stop();
    });
}

#[test]
fn says_when_work_in_flight_not_recorded_spend_filled_the_window() {
    world(async {
        let wall = Wall::new();
        let manager = unified();
        daily_limit(&manager, 5.0);
        spend(&manager, 2.0, BudgetSource::Chat, None);
        // An outstanding reservation counts against the wall, not in the recorded spend.
        manager.reserve(3.0, BudgetSource::Chat, None).unwrap();
        let heartbeat = wall.heartbeat();
        heartbeat.set_unified_budget_manager(manager);
        heartbeat.start().unwrap();

        assert_eq!(
            heartbeat.fire_now("t1", None).unwrap(),
            TriggerFireOutcome::Refused {
                gate: TriggerFireGate::BudgetExceeded,
                reason: "the global daily budget is exhausted ($2.00 of $5.00, the rest reserved by work in flight)".to_owned(),
            }
        );
        heartbeat.stop().unwrap();
        wall.router.stop();
    });
}

#[test]
fn emits_a_second_warning_on_a_fresh_crossing_after_the_sliding_window_drained() {
    world(async {
        let rig = Rig::new(); // warnPct 0.8
        rig.money.used_usd.set(8.5);
        rig.trigger("idle", false); // the warning check runs per trigger
        let warnings = || rig.events.warnings().len();
        let next_tick = || advance(INTERVAL_MS + 10.0);
        let heartbeat = rig.started();
        next_tick().await; // 0.85 -> warning
        assert_eq!(warnings(), 1);

        rig.money.used_usd.set(3.0); // window drained; never reached 1.0
        next_tick().await;
        assert_eq!(rig.money.reads.get(), 2);
        assert_eq!(warnings(), 1);

        rig.money.used_usd.set(9.5); // fresh crossing: the operator must hear about it
        next_tick().await;
        assert_eq!(warnings(), 2);

        next_tick().await; // still 0.95: edge-triggered
        assert_eq!(warnings(), 2);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn emits_one_warning_while_pct_oscillates_around_warn_pct() {
    world(async {
        let rig = Rig::new(); // warnPct 0.8
        rig.money.used_usd.set(8.1);
        rig.trigger("idle", false);
        let warnings = || rig.events.warnings();
        let heartbeat = rig.started();
        let tick = async |used_usd: f64| {
            rig.money.used_usd.set(used_usd);
            heartbeat.clone().tick().await.unwrap();
        };

        tick(8.1).await; // 0.81 -> first (and only legitimate) warning
        assert_eq!(warnings().len(), 1);

        // Either side of the threshold for the rest of the day.
        for next in [7.9, 8.1, 7.9, 8.1, 7.95, 8.05] {
            tick(next).await;
        }
        assert_eq!(warnings().len(), 1);

        // A real recovery clears the dead band (warnPct - 0.05 = 0.75)...
        tick(7.0).await;
        assert_eq!(warnings().len(), 1);

        // ...and the next genuine crossing is announced.
        tick(8.2).await;
        assert_eq!(warnings().len(), 2);
        assert_eq!(warnings()[1], (8.2 / 10.0, 10.0));
        assert!((warnings()[1].0 - 0.82).abs() < 1e-12);
        heartbeat.stop().unwrap();
    });
}

/// `{ runCycle: vi.fn() }`.
#[derive(Default)]
struct Engine(Cell<u32>, RefCell<Vec<bool>>);

impl ConsolidationEngine for Engine {
    fn run_cycle(
        &self,
        signal: AbortSignal,
    ) -> LocalFuture<'static, Result<ConsolidationCycle, AppError>> {
        self.0.set(self.0.get() + 1);
        self.1.borrow_mut().push(signal.aborted());
        Box::pin(std::future::ready(Ok(ConsolidationCycle {
            status: "completed".to_owned(),
            processed: 0.0,
            remaining: 0.0,
            clusters_found: 0.0,
            cost_usd: 0.0,
        })))
    }
}

/// `idleEngine()`, after `manager` is set, then one tick; how many cycles started.
async fn cycles_of_an_idle_tick(
    manager: Rc<sb_budget::budget::unified_budget_manager::UnifiedBudgetManager>,
) -> u32 {
    let rig = Rig::new();
    let heartbeat = rig.heartbeat();
    heartbeat.set_unified_budget_manager(manager);
    let engine = Rc::new(Engine::default());
    heartbeat.set_consolidation_engine(engine.clone(), 0.0);
    heartbeat.start().unwrap();

    heartbeat.clone().tick().await.unwrap();
    flush().await;
    heartbeat.stop().unwrap();
    assert_eq!(rig.events.named("daemon:tick").len(), 1);
    engine.0.get()
}

#[test]
fn does_not_start_a_cycle_once_the_daemon_sub_limit_is_reached() {
    world(async {
        let manager = unified();
        daemon_sub_limit(&manager, 5.0);
        spend(&manager, 6.0, BudgetSource::Daemon, None);
        assert_eq!(cycles_of_an_idle_tick(manager).await, 0);
    });
}

#[test]
fn does_not_start_a_cycle_once_the_global_daily_budget_is_exhausted() {
    world(async {
        let manager = unified();
        daily_limit(&manager, 2.0);
        spend(&manager, 3.0, BudgetSource::Chat, None);
        assert!(manager.is_global_exceeded(Default::default()).unwrap());
        assert_eq!(cycles_of_an_idle_tick(manager).await, 0);
    });
}

#[test]
fn still_starts_a_cycle_under_budget() {
    world(async {
        let manager = unified();
        daemon_sub_limit(&manager, 5.0);
        spend(&manager, 1.0, BudgetSource::Daemon, None);
        assert_eq!(cycles_of_an_idle_tick(manager).await, 1);
    });
}
