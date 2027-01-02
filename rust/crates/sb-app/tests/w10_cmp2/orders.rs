//! The moved clocks themselves: after a leap the same timers fire in the same order in Node, whose
//! loop was busy, in Node under `clock.mjs`, and in the port under `sb_rt::move_clock`.

use std::cell::RefCell;
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};

use sb_replay::TempDir;
use sb_rt::{AbortSignal, set_interval, set_timeout};

use super::stage::CLOCK;

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/w10_cmp2/orders.mjs");

type Fired = Rc<RefCell<Vec<&'static str>>>;

/// Its name in `orders.mjs`, what arms its timers, and their order.
type Case = (&'static str, fn(&Fired), &'static str);

fn busy(ms: u64) {
    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(ms) {
        std::hint::spin_loop();
    }
}

fn say(fired: &Fired, name: &'static str) -> impl Fn() + 'static {
    let fired = fired.clone();
    move || fired.borrow_mut().push(name)
}

fn cleared_head(fired: &Fired) {
    let head = set_timeout(600.0, say(fired, "head"));
    busy(20);
    set_timeout(610.0, say(fired, "610"));
    busy(20);
    set_timeout(600.0, say(fired, "600"));
    head.clear();
}

fn cleared_unref_head(fired: &Fired) {
    let head = set_timeout(600.0, say(fired, "head"));
    head.unref();
    head.clear();
    busy(20);
    set_timeout(610.0, say(fired, "610"));
    busy(20);
    set_timeout(600.0, say(fired, "600"));
}

fn interval(fired: &Fired) {
    let every = set_interval(100.0, say(fired, "interval"));
    let end = say(fired, "300");
    set_timeout(300.0, move || {
        end();
        every.clear();
    });
}

fn abort_timeout(fired: &Fired) {
    let signal = AbortSignal::timeout(500.0).expect("a delay");
    let abort = say(fired, "abort");
    signal.add_listener(move |_| {
        abort();
        Ok(())
    });
    set_timeout(400.0, say(fired, "400"));
    set_timeout(600.0, say(fired, "600"));
}

fn port(arm: fn(&Fired)) -> String {
    let fired = Fired::default();
    let seen = fired.clone();
    sb_rt::run(async move {
        arm(&seen);
        sb_rt::move_clock(0, 1000);
        sb_rt::sleep(300.0).await;
    })
    .expect("a run");
    sb_rt::move_clock(0, 0);
    let fired = fired.borrow();
    fired.join(" ")
}

fn node(case: &str, moved: bool) -> String {
    let folder = TempDir::new().expect("a folder");
    let mut node = Command::new("node");
    if moved {
        node.args(["--import", CLOCK])
            .env("SB_CLOCK_FILE", folder.join("clock"))
            .env("SB_CLOCK_START", super::stage::T0.to_string());
    }
    let out = node.args([SCRIPT, case]).output().expect("node runs");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

pub fn run() {
    let cases: [Case; 4] = [
        ("cleared_head", cleared_head, "600 610"),
        ("cleared_unref_head", cleared_unref_head, "600 610"),
        ("interval", interval, "interval 300"),
        ("abort_timeout", abort_timeout, "400 abort 600"),
    ];
    for (name, arm, order) in cases {
        assert_eq!(node(name, false), order, "{name}: Node");
        assert_eq!(node(name, true), order, "{name}: Node under clock.mjs");
        assert_eq!(port(arm), order, "{name}: the port");
    }
}
