//! `core/event-bus.test.ts` and `core/event-bus-listener-errors.test.ts`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_rt::{Bus, BusListener, Emit, Event, Handled, Thrown, sleep};

#[derive(Clone)]
struct ToolResult(Rc<str>);

impl Event for ToolResult {
    fn name(&self) -> &'static str {
        "tool:result"
    }
}

fn tool_result(tool: &str) -> ToolResult {
    ToolResult(tool.into())
}

type Log = Rc<RefCell<Vec<String>>>;
/// (event, message, warn) of each report.
type Reports = Rc<RefCell<Vec<(&'static str, String, bool)>>>;

fn bus() -> (Bus<ToolResult>, Reports) {
    let reports = Reports::default();
    let kept = reports.clone();
    let bus = Bus::new(
        move |error| {
            let report = (error.event, error.message.to_owned(), error.warn);
            kept.borrow_mut().push(report);
        },
        || 0.0,
    );
    (bus, reports)
}

fn sync(listener: impl Fn(&ToolResult) + 'static) -> BusListener<ToolResult> {
    Rc::new(move |event: &ToolResult| {
        listener(event);
        Handled::Done(Ok(()))
    })
}

fn later(millis: f64, then: impl Fn(&ToolResult) + Clone + 'static) -> BusListener<ToolResult> {
    Rc::new(move |event: &ToolResult| {
        let (event, then) = (event.clone(), then.clone());
        Handled::Pending(Box::pin(async move {
            sleep(millis).await;
            then(&event);
            Ok(())
        }))
    })
}

fn named(log: &Log, name: &'static str) -> BusListener<ToolResult> {
    let log = log.clone();
    sync(move |_| log.borrow_mut().push(name.to_owned()))
}

fn run(test: impl Future<Output = ()> + 'static) {
    let finished = Rc::new(Cell::new(false));
    let done = finished.clone();
    let ran = sb_rt::run(async move {
        test.await;
        done.set(true);
    });
    assert!(ran.is_ok() && finished.get());
}

#[test]
fn emits_event_and_sync_listener_receives_correct_typed_payload() {
    run(async {
        let (bus, _) = bus();
        let received = Rc::new(RefCell::new(Vec::new()));
        let kept = received.clone();
        bus.on(
            "tool:result",
            &sync(move |event| kept.borrow_mut().push(event.0.clone())),
        );
        let event = tool_result("write_file");
        bus.emit(&event);
        assert_eq!(received.borrow().len(), 1);
        assert!(Rc::ptr_eq(&received.borrow()[0], &event.0));
    });
}

#[test]
fn emits_event_and_async_listener_receives_correct_typed_payload() {
    run(async {
        let (bus, _) = bus();
        let received = Rc::new(RefCell::new(Vec::new()));
        let kept = received.clone();
        bus.on(
            "tool:result",
            &later(10.0, move |event| kept.borrow_mut().push(event.0.clone())),
        );
        let event = tool_result("read_file");
        bus.emit(&event);
        bus.shutdown().await;
        assert_eq!(received.borrow().len(), 1);
        assert!(Rc::ptr_eq(&received.borrow()[0], &event.0));
    });
}

#[test]
fn multiple_listeners_on_same_event_type_all_receive_the_payload() {
    run(async {
        let (bus, _) = bus();
        let results = Log::default();
        for name in ["listener-1", "listener-2", "listener-3"] {
            bus.on("tool:result", &named(&results, name));
        }
        bus.emit(&tool_result("read_file"));
        assert_eq!(
            *results.borrow(),
            ["listener-1", "listener-2", "listener-3"]
        );
    });
}

#[test]
fn i_event_emitter_interface_only_exposes_emit_type_assertion() {
    run(async {
        let (bus, _) = bus();
        let results = Log::default();
        bus.on("tool:result", &named(&results, "heard"));
        let emitter: &dyn Emit<ToolResult> = &bus;
        emitter.emit(&tool_result("read_file"));
        assert_eq!(*results.borrow(), ["heard"]);
    });
}

#[test]
fn on_off_correctly_subscribe_unsubscribe_listeners() {
    run(async {
        let (bus, _) = bus();
        let results = Log::default();
        let listener = named(&results, "called");
        bus.on("tool:result", &listener);
        bus.emit(&tool_result("read_file"));
        assert_eq!(results.borrow().len(), 1);
        bus.off("tool:result", &listener);
        bus.emit(&tool_result("read_file"));
        assert_eq!(results.borrow().len(), 1);
    });
}

#[test]
fn off_for_unregistered_listener_does_not_throw() {
    run(async {
        let (bus, _) = bus();
        bus.off("tool:result", &sync(|_| ()));
    });
}

#[test]
fn shutdown_waits_for_in_flight_async_listeners_to_complete_before_resolving() {
    run(async {
        let (bus, _) = bus();
        let completed = Rc::new(Cell::new(false));
        let done = completed.clone();
        bus.on("tool:result", &later(50.0, move |_| done.set(true)));
        bus.emit(&tool_result("read_file"));
        assert!(!completed.get());
        bus.shutdown().await;
        assert!(completed.get());
    });
}

#[test]
fn shutdown_prevents_new_events_from_being_processed_emit_after_shutdown_is_no_op() {
    run(async {
        let (bus, _) = bus();
        let received = Log::default();
        bus.on("tool:result", &named(&received, "heard"));
        bus.shutdown().await;
        bus.emit(&tool_result("read_file"));
        assert!(received.borrow().is_empty());
    });
}

#[test]
fn listener_error_is_caught_and_does_not_propagate_to_emitter_or_other_listeners() {
    run(async {
        let (bus, _) = bus();
        let results = Log::default();
        let failing: BusListener<ToolResult> =
            Rc::new(|_: &ToolResult| Handled::Done(Err(Thrown("listener-1 exploded".into()))));
        bus.on("tool:result", &failing);
        bus.on("tool:result", &named(&results, "listener-2-ok"));
        bus.emit(&tool_result("read_file"));
        assert_eq!(*results.borrow(), ["listener-2-ok"]);
    });
}

#[test]
fn events_with_no_listeners_do_not_throw() {
    run(async {
        let (bus, reports) = bus();
        bus.emit(&tool_result("read_file"));
        assert!(reports.borrow().is_empty());
    });
}

#[test]
fn reports_a_failing_listener_at_warn_then_rate_limits_it_to_debug() {
    run(async {
        let (bus, reports) = bus();
        let failing: BusListener<ToolResult> =
            Rc::new(|_: &ToolResult| Handled::Done(Err(Thrown("subscriber broke".into()))));
        bus.on("tool:result", &failing);
        bus.emit(&tool_result("file_read"));
        bus.emit(&tool_result("file_read"));
        let report = |warn| ("tool:result", "subscriber broke".to_owned(), warn);
        assert_eq!(*reports.borrow(), [report(true), report(false)]);
        bus.shutdown().await;
    });
}

#[test]
fn subscribing_the_same_listener_twice_is_one_subscription_that_off_removes() {
    run(async {
        let (bus, _) = bus();
        let calls = Log::default();
        let listener = named(&calls, "called");
        bus.on("tool:result", &listener);
        bus.on("tool:result", &listener);
        bus.emit(&tool_result("file_read"));
        assert_eq!(calls.borrow().len(), 1);
        bus.off("tool:result", &listener);
        bus.emit(&tool_result("file_read"));
        assert_eq!(calls.borrow().len(), 1);
        assert_eq!(bus.listener_count("tool:result"), 0);
        bus.shutdown().await;
    });
}
