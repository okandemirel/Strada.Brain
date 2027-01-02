//! `channels/web/instance-access.test.ts`, "classifies what the detector actually parses out
//! of a typed line". Here, where both the detector and the access model can be reached.

#![allow(clippy::panic)]

use sb_contracts::tasks::types::ClassificationResult;
use sb_goals::tasks::command_detector::{Detection, detect_command};
use sb_security::channels::web::instance_access::{CommandAuthorization, command_privilege};

#[test]
fn classifies_what_the_detector_actually_parses_out_of_a_typed_line() {
    for line in ["/daemon stop", "/model pin openai/gpt-5"] {
        let Detection::Classified(ClassificationResult::Command(parsed)) =
            detect_command(&line.into())
        else {
            panic!("not a command: {line}");
        };
        let CommandAuthorization::OwnerOnly { surface } =
            command_privilege(parsed.command, &parsed.args)
        else {
            panic!("not owner-only: {line}");
        };
        assert_eq!(surface.as_str(), "instance:control", "{line}");
    }
}
