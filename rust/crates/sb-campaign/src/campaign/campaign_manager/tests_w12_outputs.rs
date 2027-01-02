//! Outputs the manager scenarios mask or do not reach (`W12-CAMP1/record-outputs.ts`): the
//! clock text of a self-revival, the dates of waived rows and the probes across `dispose`.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use sb_acceptance::campaign::campaign_storage::codec::decode_ledger;
use sb_acceptance::campaign::scope_report::ledger_lines;
use sb_js::json::Value;
use sb_replay::{Case, Outcome};
use sb_rt::{AbortController, AbortReason, abortable};

use super::tests_camt1_support::case;

fn recorded(op: &str) -> Vec<Case> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-campaign/W12-CAMP1/outputs.json");
    let cases: Vec<Case> = sb_replay::load(&path)
        .unwrap()
        .into_iter()
        .filter(|case| case.op == op)
        .collect();
    assert!(!cases.is_empty(), "{op}");
    cases
}

fn said(case: &Case) -> String {
    match &case.expect {
        Outcome::Ok(value) => sb_js::json::stringify(value).unwrap(),
        Outcome::Err { message, .. } => message.clone(),
    }
}

fn array(lines: impl IntoIterator<Item = Value>) -> String {
    sb_js::json::stringify(&Value::Array(lines.into_iter().collect())).unwrap()
}

#[test]
fn a_self_revival_names_the_clock_as_the_original_does() {
    case(async |h| {
        for recorded in recorded("clock") {
            let zone = recorded.input.get("zone").and_then(Value::as_str).unwrap();
            let manager = h.new_manager(|options| {
                options.env.insert("TZ".to_owned(), zone.to_string_lossy());
            });
            let times = recorded
                .input
                .get("times")
                .and_then(Value::as_array)
                .unwrap();
            let actual = array(
                times
                    .iter()
                    .map(|at| manager.locale_time(at.as_number().unwrap()).into()),
            );
            assert_eq!(actual, said(&recorded), "{}", recorded.name);
        }
    });
}

#[test]
fn a_waived_row_is_dated_as_the_original_dates_it() {
    for case in recorded("waived") {
        let ledger = decode_ledger(case.input.get("ledger").unwrap());
        let actual = match ledger_lines(&ledger) {
            Ok(lines) => array(lines.into_iter().map(Value::from)),
            Err(error) => error.message,
        };
        assert_eq!(actual, said(&case), "{}", case.name);
    }
}

#[test]
fn dispose_waits_for_the_probes_as_the_original_does() {
    case(async |h| {
        let manager = h.new_manager(|_| {});
        let said_so: Rc<RefCell<Vec<Value>>> = Rc::default();
        let say = {
            let said_so = said_so.clone();
            move |line: &str| said_so.borrow_mut().push(line.into())
        };
        let finish = AbortController::new();
        let signal = finish.signal().clone();
        let running = manager
            .probe(async move {
                let _ = abortable(std::future::pending::<()>(), &signal).await;
            })
            .unwrap();
        let first = sb_rt::start({
            let say = say.clone();
            async move {
                running.await;
                say("probe ran");
            }
        });
        let disposing = manager.dispose().unwrap();
        let disposed = sb_rt::start({
            let say = say.clone();
            async move {
                disposing.await;
                say("disposed");
            }
        });
        sb_rt::idle().await;
        say("probe still running");
        let late = manager.probe(async {});
        say(&late.map(drop).unwrap_err().to_string());
        finish.abort(AbortReason::Aborted);
        first.await;
        disposed.await;
        manager.dispose().unwrap().await;
        say("disposed again");
        let actual = array(said_so.borrow().iter().cloned());
        assert_eq!(actual, said(&recorded("probes")[0]));
    });
}
