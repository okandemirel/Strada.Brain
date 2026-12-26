//! `core/auto-updater-restart.test.ts`.

// `string_slice`: the commit ids are ASCII constants.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::string_slice)]

mod updater_common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_app::core::auto_updater::AutoUpdater;
use sb_replay::TempDir;
use sb_rt::{Task, start, use_virtual_time};
use updater_common::*;

/// The install and state folders of a case.
struct Folders {
    dir: TempDir,
    state: TempDir,
}

fn folders() -> Folders {
    let dir = TempDir::new().unwrap();
    mkdir(&dir.join(".git"));
    Folders {
        dir,
        state: TempDir::new().unwrap(),
    }
}

fn daemon_rig(folders: &Folders, notify: bool) -> Rig {
    let mut rig = Rig::new(&folders.dir.path(), &folders.state.path());
    rig.config.notify = notify;
    rig.config.auto_restart = true;
    rig.config.auto_restart_delay_ms = Some(1000.0);
    rig.options.is_daemon_process = Some(Rc::new(|| true));
    rig
}

#[test]
fn restarts_the_daemon_after_a_successful_update_even_with_notices_off() {
    let folders = folders();
    run(async move {
        use_virtual_time();
        let mut rig = daemon_rig(&folders, false);
        rig.options.command_runner = Some(silent());
        let updater = rig.build();

        updater.test_start_idle_monitoring();
        advance(30_000).await;
        advance(1_000).await;

        assert_eq!(rig.kills.get(), 1);
        assert!(rig.notices.borrow().is_empty());
        updater.shutdown();
    });
}

#[test]
fn waits_for_work_that_started_during_the_update_before_restarting() {
    let folders = folders();
    run(async move {
        use_virtual_time();
        let mut rig = daemon_rig(&folders, false);
        let running = rig.running.clone();
        let registry = rig.registry.clone();
        rig.options.command_runner = Some(runner(&Calls::default(), move |call| {
            if call.cmd == "npm" && call.args.get(1).is_some_and(|a| a == "build") {
                // The next sprint was submitted while the build ran.
                running.set(true);
                registry.record_activity("cli", "chat");
            }
            ok("")
        }));
        let updater = rig.build();

        updater.test_start_idle_monitoring();
        advance(30_000).await;
        advance(1_000).await;
        assert_eq!(rig.kills.get(), 0);

        rig.running.set(false);
        advance(60_000).await;
        assert_eq!(
            rig.kills.get(),
            0,
            "restarted while the chat was still active"
        );

        advance(5 * 60_000).await;
        assert_eq!(rig.kills.get(), 1);
        updater.shutdown();
    });
}

const FIRST: &str = "1111111111111111111111111111111111111111";
const SECOND: &str = "2222222222222222222222222222222222222222";

type Gate = Task<()>;
/// What a step of the rig waits for, by the head it runs on or by nothing.
type Hook = Rc<dyn Fn(&str) -> Option<Gate>>;

fn no_hook() -> Hook {
    Rc::new(|_| None)
}

/// A checkout one commit behind, whose origin the case moves. Every pull, build and `SIGTERM`
/// lands in `events`, in order; the `SIGTERM` shuts the updater down as the shutdown handlers
/// do.
struct RestartRig {
    folders: Folders,
    head: Rc<RefCell<String>>,
    remote: Rc<RefCell<String>>,
    events: Rc<RefCell<Vec<String>>>,
    rig: Rig,
    updater: AutoUpdater,
}

impl RestartRig {
    fn events(&self) -> Vec<String> {
        self.events.borrow().clone()
    }

    fn pending_file(&self) -> String {
        read(&self.folders.dir.join(".strada/pending-update"))
    }
}

/// `on_build` runs inside `npm run build`, `on_fetch` inside `git fetch`; the step waits for
/// what they return.
fn restart_rig(on_build: Hook, on_fetch: Hook) -> RestartRig {
    let folders = folders();
    let head = Rc::new(RefCell::new("0".repeat(40)));
    let remote = Rc::new(RefCell::new(FIRST.to_owned()));
    let events: Rc<RefCell<Vec<String>>> = Rc::default();
    let mut rig = daemon_rig(&folders, true);
    let (h, r, e) = (head.clone(), remote.clone(), events.clone());
    rig.options.command_runner = Some(runner(&Calls::default(), move |call| {
        let sub = call.args.join(" ");
        let gated = |gate: Option<Gate>, output: String| match gate {
            Some(gate) => start(async move {
                gate.await;
                Ok(output)
            }),
            None => ok(output),
        };
        if call.cmd == "npm" && sub == "run build" {
            e.borrow_mut()
                .push(format!("npm run build {}", &h.borrow()[..4]));
            let head = h.borrow().clone();
            return gated(on_build(&head), String::new());
        }
        if call.cmd != "git" {
            return ok("");
        }
        if sub == "rev-parse --abbrev-ref --symbolic-full-name @{upstream}" {
            return ok("origin/main\n");
        }
        if sub.starts_with("fetch") {
            return gated(on_fetch(""), String::new());
        }
        if sub == "rev-parse HEAD" {
            return ok(format!("{}\n", h.borrow()));
        }
        if sub == "rev-parse origin/main" {
            return ok(format!("{}\n", r.borrow()));
        }
        if sub.starts_with("rev-list --count") {
            return ok(if *h.borrow() == *r.borrow() {
                "0\n"
            } else {
                "1\n"
            });
        }
        if sub == "show origin/main:package.json" {
            let version = if *r.borrow() == SECOND {
                "4.2.941"
            } else {
                "4.2.940"
            };
            return ok(format!(r#"{{"version":"{version}"}}"#));
        }
        if sub.starts_with("pull") {
            e.borrow_mut()
                .push(format!("git pull {}", &r.borrow()[..4]));
            let remote = r.borrow().clone();
            *h.borrow_mut() = remote;
        }
        ok("")
    }));
    rig.options.source_launcher_refresher = Some(healthy());
    rig.options.health_checker = Some(healthy());
    let updater = rig.build();
    let (e, u) = (events.clone(), updater.clone());
    *rig.on_kill.borrow_mut() = Some(Box::new(move || {
        e.borrow_mut().push("SIGTERM".to_owned());
        u.shutdown();
    }));
    RestartRig {
        folders,
        head,
        remote,
        events,
        rig,
        updater,
    }
}

const FIRST_UPDATE: [&str; 2] = ["git pull 1111", "npm run build 1111"];
const UPDATE_THEN_RESTART: [&str; 3] = ["git pull 1111", "npm run build 1111", "SIGTERM"];

#[test]
fn starts_no_update_while_a_restart_onto_the_last_one_is_pending_and_leaves_it_to_the_restarted_process()
 {
    run(async {
        use_virtual_time();
        // The second build takes minutes, as a real one does: long enough for the restart's
        // next look to land inside it.
        let second_build = Task::<()>::pending();
        let running: Rc<RefCell<Option<Rc<Cell<bool>>>>> = Rc::default();
        let (gate, sprint) = (second_build.clone(), running.clone());
        let rig = restart_rig(
            Rc::new(move |head| {
                if head == FIRST {
                    // The next sprint starts during the build.
                    sprint.borrow().as_ref().unwrap().set(true);
                }
                (head == SECOND).then(|| gate.clone())
            }),
            no_hook(),
        );
        *running.borrow_mut() = Some(rig.rig.running.clone());

        rig.updater.test_start_idle_monitoring();
        advance(30_000).await; // t=30s: the first update
        advance(1_000).await; // t=31s: its restart waits; next look at t=61s
        assert_eq!(rig.events(), FIRST_UPDATE);

        // t=41s: a push lands and the webhook queues it; its idle loop looks at t=71s.
        advance(10_000).await;
        *rig.remote.borrow_mut() = SECOND.to_owned();
        let result = rig.updater.request_immediate_check().await.unwrap();
        assert!(result.available);

        // t=65s: the sprint ends, between the restart's look and the update loop's.
        advance(24_000).await;
        rig.rig.running.set(false);
        advance(5 * 60_000).await;

        assert_eq!(rig.events(), UPDATE_THEN_RESTART);
        // The restarted process finds it again (init checks first).
        assert_eq!(rig.pending_file(), "4.2.941");
        second_build.settle(());
        rig.updater.shutdown();
    });
}

#[test]
fn keeps_an_update_queued_during_the_last_one_for_the_restarted_process() {
    run(async {
        use_virtual_time();
        let build = Task::<()>::pending();
        let gate = build.clone();
        let rig = restart_rig(Rc::new(move |_| Some(gate.clone())), no_hook());

        rig.updater.test_start_idle_monitoring();
        advance(30_000).await;
        assert_eq!(rig.events(), FIRST_UPDATE);

        *rig.remote.borrow_mut() = SECOND.to_owned();
        assert!(
            rig.updater
                .request_immediate_check()
                .await
                .unwrap()
                .available
        );
        build.settle(());
        advance(1_000).await;

        assert_eq!(rig.events(), UPDATE_THEN_RESTART);
        assert_eq!(rig.pending_file(), "4.2.941");
        rig.updater.shutdown();
    });
}

#[test]
fn arms_one_restart_however_often_it_is_asked_for() {
    run(async {
        use_virtual_time();
        let rig = restart_rig(no_hook(), no_hook());
        rig.rig.running.set(true);

        rig.updater.test_restart_when_idle(1000.0);
        rig.updater.test_restart_when_idle(1000.0);
        advance(10_000).await;
        rig.rig.running.set(false);
        advance(5 * 60_000).await;

        assert_eq!(rig.events(), ["SIGTERM"]);
        rig.updater.shutdown();
    });
}

#[test]
fn does_not_restart_while_this_processs_update_is_still_running() {
    run(async {
        use_virtual_time();
        let build = Task::<()>::pending();
        let gate = build.clone();
        let rig = restart_rig(Rc::new(move |_| Some(gate.clone())), no_hook());

        let update = rig.updater.perform_update();
        advance(0).await;
        assert_eq!(rig.events(), FIRST_UPDATE);

        rig.updater.test_restart_when_idle(1000.0);
        advance(5 * 60_000).await;
        assert_eq!(
            rig.events(),
            FIRST_UPDATE,
            "SIGTERM sent in the middle of the build"
        );

        build.settle(());
        assert!(update.await.unwrap());
        advance(60_000).await;
        assert_eq!(rig.events(), UPDATE_THEN_RESTART);
        assert_eq!(*rig.head.borrow(), FIRST);
        rig.updater.shutdown();
    });
}

#[test]
fn starts_no_update_once_the_updater_has_shut_down() {
    run(async {
        use_virtual_time();
        let fetch = Task::<()>::pending();
        let fetches: Rc<Cell<usize>> = Rc::default();
        let (gate, count) = (fetch.clone(), fetches.clone());
        let rig = restart_rig(
            no_hook(),
            Rc::new(move |_| {
                count.set(count.get() + 1);
                (count.get() == 1).then(|| gate.clone())
            }),
        );

        rig.updater.test_start_idle_monitoring();
        advance(30_000).await;
        assert_eq!(fetches.get(), 1);

        rig.updater.shutdown();
        fetch.settle(());
        advance(60_000).await;

        assert!(rig.events().is_empty());
        rig.updater.shutdown();
    });
}

#[test]
fn keeps_saying_a_restart_waits_and_asks_for_one_by_hand_after_two_hours_without_forcing_it() {
    run_logged(async {
        use_virtual_time();
        let rig = restart_rig(no_hook(), no_hook());
        rig.rig.running.set(true);
        // The ring is shorter than what three hours log, so it is read every hour.
        let mut infos = 0;
        let mut warns = 0;

        rig.updater.test_restart_when_idle(1000.0);
        for _ in 0..3 {
            let mark = log_mark();
            advance(60 * 60_000).await;
            let logged = logged_since(&mark);
            infos += messages(&logged, "info")
                .iter()
                .filter(|m| m.starts_with("Auto-update restart waits"))
                .count();
            warns += messages(&logged, "warn")
                .iter()
                .filter(|m| m.starts_with("Auto-update restart still waits"))
                .count();
        }

        assert!(infos >= 6, "{infos}");
        assert_eq!(warns, 1);
        assert!(
            rig.rig
                .said()
                .contains(&format!("stopping PID {} is enough", std::process::id()))
        );
        assert!(rig.events().is_empty());
        rig.updater.shutdown();
    });
}
