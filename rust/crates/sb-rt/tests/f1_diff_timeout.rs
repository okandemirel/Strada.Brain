//! `AbortSignal::timeout` keeps nothing alive: the cases of
//! `fixtures/sb-rt/F1-DIFF/record-timeout.ts`, recorded from Node. `idle` is where a process
//! with nothing else to do would end.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::json::{self, Value};
use sb_rt::{AbortSignal, idle, set_timeout, use_virtual_time};

#[test]
fn a_timeout_signal_alone_does_not_keep_the_run_waiting() {
    let cases = json::parse(include_str!("../../../fixtures/sb-rt/F1-DIFF/timeout.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let number = |key| case.get(key).and_then(Value::as_number);
        let (delay, timer) = (number("signal").unwrap(), number("timer"));
        let listened = case.get("listened") == Some(&Value::Bool(true));
        let log: Rc<RefCell<Vec<Value>>> = Rc::default();
        let seen = log.clone();
        let aborted = sb_rt::run(async move {
            use_virtual_time();
            let signal = AbortSignal::timeout(delay).unwrap();
            if listened {
                let log = seen.clone();
                signal.add_listener(move |_| {
                    log.borrow_mut().push("abort".into());
                    Ok(())
                });
            }
            if let Some(ms) = timer {
                set_timeout(ms, move || seen.borrow_mut().push("timer".into()));
            }
            idle().await;
            signal.aborted()
        })
        .unwrap();
        assert_eq!(
            Some(&Value::Array(log.take())),
            case.get("log"),
            "{delay} {timer:?}"
        );
        assert_eq!(
            Some(&Value::Bool(aborted)),
            case.get("aborted"),
            "{delay} {timer:?}"
        );
    }
}
