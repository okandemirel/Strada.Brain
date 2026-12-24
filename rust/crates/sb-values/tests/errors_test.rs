//! `src/common/errors.test.ts`.

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::JsString;
use sb_values::common::errors::{Rejection, emit_unhandled_rejection, setup_global_error_handlers};

type Lines = Rc<RefCell<Vec<String>>>;

fn install() -> (Lines, Lines, impl Fn()) {
    let printed = Lines::default();
    let handed = Lines::default();
    let (lines, errors) = (printed.clone(), handed.clone());
    let remove = setup_global_error_handlers(
        Rc::new(move |line: &JsString| lines.borrow_mut().push(line.to_string_lossy())),
        Some(Rc::new(move |e: &Rejection| {
            errors.borrow_mut().push(e.message.to_string_lossy());
        })),
    );
    (printed, handed, remove)
}

#[test]
fn redacts_secrets_from_what_it_prints_and_still_hands_the_error_on() {
    let (printed, handed, _remove) = install();
    // Put together here, so that no scanner takes the source for a leak.
    let secret = ["sk-ant-api03-", "CANARYSECRETVALUE1234567890abcdefXYZ"].concat();
    let message = JsString::from(format!("provider rejected key {secret}"));
    emit_unhandled_rejection(&Rejection {
        name: "Error".into(),
        message,
        stack: None,
    });
    let output = printed.borrow().join(" ");
    assert!(output.contains("Unhandled Rejection"), "{output}");
    assert!(output.contains("provider rejected key"), "{output}");
    assert!(
        !output.contains("CANARYSECRETVALUE1234567890abcdefXYZ"),
        "{output}"
    );
    assert_eq!(handed.borrow().len(), 1);
}

#[test]
fn returns_a_function_that_removes_the_handler() {
    let (printed, handed, remove) = install();
    remove();
    let after = Rejection {
        name: "Error".into(),
        message: "late".into(),
        stack: None,
    };
    assert!(!emit_unhandled_rejection(&after));
    assert!(printed.borrow().is_empty());
    assert!(handed.borrow().is_empty());
}
