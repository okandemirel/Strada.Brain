//! Paths that differ only in a unit `String` cannot hold are still two paths.

#![allow(clippy::unwrap_used)]

mod review_common;

use review_common::*;
use sb_js::JsString;
use sb_verify::agents::autonomy::completion_review_answers::*;

#[test]
fn a_write_of_another_lone_surrogate_name_does_not_answer_the_failed_write() {
    let write = |ok: bool, unit: u16| {
        let mut name = vec![u16::from(b'a'), unit];
        name.extend(".txt".encode_utf16());
        let mut made = step("file_write", ok, "Error: could not write file", 1.0);
        made.target_path = Some(JsString::from_units(name));
        made
    };
    let answered = |later: u16| {
        let steps = [write(false, 0xD800), write(true, later)];
        let run = FailureRun {
            steps: &steps,
            task: "",
        };
        failure_answered_by(&steps[0], &steps[1..], None, &run)
            .unwrap()
            .map(|a| a.kind)
    };

    assert_eq!(answered(0xDC00), None);
    assert_eq!(answered(0xD800), Some(AnswerKind::SamePath));
}
