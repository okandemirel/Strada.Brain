//! The shadow driver's proof: two runs of one stand-in program, alike or with one effect
//! planted, and the original's provider client against the sink. Needs `node` and the
//! repository's `node_modules`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::time::Duration;

use common::{bench, stand_in};
use sb_replay::shadow::{Entry, Input, Seed, ShadowError, Side, differences};
use sb_replay::sink::{Reply, cassette, script};

fn input() -> Input {
    Input {
        stdin: b"why".to_vec(),
        files: vec![("home/.strada".to_owned(), Seed::Dir)],
        ..Input::default()
    }
}

fn answering() -> sb_replay::sink::Responder {
    script(vec![common::exchange(
        "POST",
        "/v1/ask",
        Reply::json(200, r#"{"answer":"because"}"#),
    )])
}

#[test]
fn two_runs_alike_have_no_differences() {
    let bench = bench().with_sink(answering).unwrap();
    let original = bench.run(&stand_in("effects.mjs"), &input()).unwrap();
    let port = bench.run(&stand_in("effects.mjs"), &input()).unwrap();
    let found = differences(&original, &port);
    assert!(found.is_empty(), "{found:?}");
    // Not an empty agreement.
    assert_eq!(
        String::from_utf8_lossy(&original.stdout),
        "{\"answer\":\"because\"}\ndone\n"
    );
    assert_eq!(
        String::from_utf8_lossy(&original.stderr),
        "a note from pid <pid>\n"
    );
    assert!(matches!(
        original.tree.get("home/store.db"),
        Some(Entry::Database { .. })
    ));
    assert!(matches!(
        original.tree.get("home/lock"),
        Some(Entry::File { bytes, .. }) if bytes.starts_with(br#"{"pid":<pid>,"#)
    ));
    assert!(original.tree.contains_key("project/here.txt"));
    assert_eq!(original.requests.len(), 1);
}

#[test]
fn each_planted_effect_is_reported_and_named() {
    let bench = bench().with_sink(answering).unwrap();
    let original = bench.run(&stand_in("effects.mjs"), &input()).unwrap();
    // The plant and what is reported for it, all of it.
    let planted: [(&str, &[&str]); 16] = [
        ("content", &["file home/out.txt"]),
        ("mode", &["mode of home/out.txt"]),
        ("missing", &["project/here.txt"]),
        ("extra", &["home/stray"]),
        ("kind", &["home/made"]),
        ("link", &["link home/link"]),
        ("row", &["database home/store.db tables.t.rows[0].q1"]),
        ("index", &["database home/store.db master[0]"]),
        ("header", &["request 0 headers"]),
        ("body", &["request 0 headers", "request 0 body"]),
        ("again", &["number of requests"]),
        ("stdout", &["stdout"]),
        ("stderr", &["stderr"]),
        ("exit", &["exit"]),
        ("signal", &["exit"]),
        ("hardlink", &["hard links"]),
    ];
    for (plant, places) in planted {
        // Windows keeps no mode bits: the plant changes nothing there.
        if cfg!(windows) && plant == "mode" {
            continue;
        }
        let port = stand_in("effects.mjs").env("PLANT", plant);
        let port = bench.run(&port, &input()).unwrap();
        let found = differences(&original, &port);
        let named: Vec<&str> = found.iter().map(|d| d.path.as_str()).collect();
        assert_eq!(named.len(), places.len(), "{plant}: {found:?}");
        for (name, place) in named.iter().zip(places) {
            assert!(name.starts_with(place), "{plant}: {found:?}");
        }
    }
}

#[test]
fn the_original_reaches_the_sink_and_nothing_else() {
    let bench = bench().with_sink(answering).unwrap();
    let port = stand_in("effects.mjs").env("PLANT", "network");
    let ran = bench.run(&port, &input()).unwrap();
    let said = String::from_utf8_lossy(&ran.stderr);
    // Three of its own, one of each resolver, one of the Node process it starts.
    assert_eq!(
        said.matches("no network in a shadow run").count(),
        6,
        "{said}"
    );
    assert_eq!(ran.requests.len(), 1);
}

#[test]
fn a_run_that_does_not_end_is_an_error_not_a_match() {
    let mut bench = bench();
    bench.timeout = Duration::from_secs(5);
    let port = stand_in("effects.mjs").env("PLANT", "hang");
    let error = bench.run(&port, &input()).unwrap_err();
    assert!(matches!(error, ShadowError::Hung { .. }), "{error}");
    let missing = Side::new("sb-replay-no-such-program");
    assert!(matches!(
        bench.run(&missing, &input()),
        Err(ShadowError::Io(_))
    ));
}

#[test]
fn the_originals_clock_and_ids_can_be_pinned() {
    let bench = bench();
    let run = |side: &Side| bench.run(side, &Input::default()).unwrap();
    let pinned = stand_in("clock.mjs")
        .env("SB_PIN_NOW", "1780000000000")
        .env("SB_PIN_SEED", "7");
    let (one, two) = (run(&pinned), run(&pinned));
    assert_eq!(differences(&one, &two), []);
    let said = String::from_utf8_lossy(&one.stdout);
    assert!(said.starts_with("1780000000000 2026-05-28T"), "{said}");
    // `Date()` answers, a date made natively is a `Date`, and the class has its name.
    assert!(
        said.contains("\nstring true true true Date true\n"),
        "{said}"
    );
    // A date given its own time keeps it.
    assert!(said.ends_with("\n1577934245000\n"), "{said}");
    let free = stand_in("clock.mjs");
    assert_eq!(differences(&run(&free), &run(&free))[0].path, "stdout");
}

#[test]
fn the_originals_provider_reads_the_sinks_answers_and_streams() {
    let recorded = || {
        let text = sb_replay::read_to_string(common::fixture("openai.json")).unwrap();
        script(cassette(&text).unwrap())
    };
    let bench = bench().with_sink(recorded).unwrap();
    let client = stand_in("provider-client.ts");
    let original = bench.run(&client, &Input::default()).unwrap();
    let again = bench.run(&client, &Input::default()).unwrap();
    assert_eq!(differences(&original, &again), []);
    let said = String::from_utf8_lossy(&original.stdout);
    let errors = String::from_utf8_lossy(&original.stderr);
    assert!(
        said.contains(r#""whole":{"text":"Hello there.","toolCalls":[],"stopReason":"end_turn","tokens":[11,3]}"#),
        "{said}{errors}"
    );
    assert!(
        said.contains(r#""streamed":{"text":"Hello there.","toolCalls":[{"id":"t1","name":"file_read","input":{"path":"notes.txt"}}],"stopReason":"tool_use","tokens":[12,7]}"#),
        "{said}{errors}"
    );
    // Two deltas of text; the provider hands on an empty one for each tool call delta.
    assert!(
        said.contains(r#""chunks":["Hel","lo there.","",""]"#),
        "{said}"
    );
    assert_eq!(original.requests.len(), 2);
    assert!(original.requests.iter().all(|r| r.scripted));
}

#[test]
fn a_child_that_outlives_the_program_is_reported_and_ended() {
    let bench = bench().with_sink(answering).unwrap();
    let original = bench.run(&stand_in("effects.mjs"), &input()).unwrap();
    let port = stand_in("effects.mjs").env("PLANT", "outlives");
    let port = bench.run(&port, &input()).unwrap();
    let found = differences(&original, &port);
    let named: Vec<&str> = found.iter().map(|d| d.path.as_str()).collect();
    assert_eq!(named, ["left running"], "{found:?}");
    // Past the time it would have written: it writes into no other run's files.
    std::thread::sleep(Duration::from_secs(5));
    let late = format!("{}/home/late", bench.root());
    assert!(!std::path::Path::new(&late).exists());
}

#[cfg(unix)] // the assertions are Unix modes that shut their owner out
#[test]
fn what_nobody_may_read_or_write_is_compared_and_cleared_away() {
    let bench = bench();
    let side = stand_in("effects.mjs").env("PLANT", "locked");
    let mut input = input();
    input.files.push((
        "project/sealed".to_owned(),
        Seed::File {
            bytes: b"invented".to_vec(),
            mode: 0,
        },
    ));
    let one = bench.run(&side, &input).unwrap();
    // The second run has to remove what the first left.
    let two = bench.run(&side, &input).unwrap();
    assert_eq!(differences(&one, &two), []);
    for (name, mode, content) in [
        ("home/secret", 0, "invented\n"),
        ("project/sealed", 0, "invented"),
    ] {
        assert!(
            matches!(
                one.tree.get(name),
                Some(Entry::File { mode: m, bytes, .. }) if *m == mode && bytes == content.as_bytes()
            ),
            "{name}: {:?}",
            one.tree.get(name)
        );
    }
    assert!(matches!(
        one.tree.get("home/shut"),
        Some(Entry::Dir { mode: 0o500 })
    ));
    assert!(one.tree.contains_key("home/shut/inside"));
    let root = bench.root();
    drop(bench);
    assert!(!std::path::Path::new(&root).exists(), "{root}");
}

#[test]
fn requests_made_at_once_are_logged_alike_on_every_run() {
    let bench = bench()
        .with_sink(|| Box::new(|_| Some(Reply::json(200, "{}"))))
        .unwrap();
    let side = stand_in("concurrent.mjs");
    let one = bench.run(&side, &Input::default()).unwrap();
    assert_eq!(one.requests.len(), 24);
    for _ in 0..3 {
        let again = bench.run(&side, &Input::default()).unwrap();
        assert_eq!(differences(&one, &again), []);
    }
}

#[test]
fn a_database_that_cannot_be_read_says_why() {
    let bench = sb_replay::shadow::Bench::new()
        .unwrap()
        .with_databases(Box::new(|_| Err("no such function: planted".to_owned())))
        .with_sink(answering)
        .unwrap();
    let original = bench.run(&stand_in("effects.mjs"), &input()).unwrap();
    let port = stand_in("effects.mjs").env("PLANT", "row");
    let port = bench.run(&port, &input()).unwrap();
    let found = differences(&original, &port);
    assert!(
        found
            .iter()
            .any(|d| d.path.contains("no such function: planted")),
        "{found:?}"
    );
}
