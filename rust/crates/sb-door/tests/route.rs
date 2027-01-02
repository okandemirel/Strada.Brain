//! What the door decides from the command line alone.

use std::ffi::{OsStr, OsString};

use sb_door::{Route, route};

fn args(line: &str) -> Vec<OsString> {
    line.split_whitespace().map(OsString::from).collect()
}

#[test]
fn preset_is_the_only_command_that_stays() {
    for line in [
        "preset",
        "preset set budget",
        "--web preset list",
        "--daemon --cli preset --help",
    ] {
        assert!(
            matches!(route(&args(line), None), Route::Preset(_)),
            "{line}"
        );
    }
    let with_rest = args("--web preset show free");
    assert_eq!(route(&with_rest, None), Route::Preset(&with_rest[2..]));
    for line in [
        "",
        "start",
        "--help",
        "-V",
        "start preset",
        "--web",
        "--config preset",
        "--web=1 preset",
        // The flag of the removed channel is no root flag: Node refuses it.
        "--teams preset list",
        "-- preset",
        "presets list",
        "help preset",
    ] {
        assert_eq!(route(&args(line), None), Route::Node, "{line}");
    }
}

#[test]
fn the_engine_switch_sends_everything_to_node() {
    let line = args("preset list");
    assert_eq!(route(&line, Some(OsStr::new("node"))), Route::Node);
    for engine in ["", "rust", "NODE"] {
        assert_eq!(
            route(&line, Some(OsStr::new(engine))),
            Route::Preset(&line[1..]),
            "{engine}"
        );
    }
}
