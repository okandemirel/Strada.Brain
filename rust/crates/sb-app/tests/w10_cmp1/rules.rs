//! The rules of `normal` and the expected list hide nothing beside what they name: of two made-up
//! runs that differ in one thing, the report says so.

use std::collections::BTreeMap;

use sb_js::json;
use sb_replay::shadow::{Effects, Entry, Exit};
use sb_replay::sink::Request;

use super::{expected, normal};

const METADATA: &str = "home/memory/agentdb/hnsw/metadata.json";

fn run() -> Effects {
    Effects {
        exit: Exit {
            code: Some(0),
            signal: None,
        },
        stdout: Vec::new(),
        stderr: Vec::new(),
        tree: BTreeMap::new(),
        links: BTreeMap::new(),
        left_running: false,
        requests: Vec::new(),
        stopped_at: None,
    }
}

fn file(name: &str, bytes: &[u8]) -> Effects {
    let mut run = run();
    add(&mut run, name, bytes);
    run
}

fn add(run: &mut Effects, name: &str, bytes: &[u8]) {
    let entry = Entry::File {
        mode: 0o644,
        bytes: bytes.to_vec(),
        unread: None,
    };
    run.tree.insert(name.to_owned(), entry);
}

fn asked(header: &str, rejected: Option<&str>) -> Effects {
    let mut run = run();
    run.requests.push(Request {
        method: "POST".to_owned(),
        target: "/api/chat".to_owned(),
        headers: vec![("accept".to_owned(), header.to_owned())],
        body: Vec::new(),
        scripted: true,
        rejected: rejected.map(str::to_owned),
    });
    run
}

fn row(shown: &str, bytes: &str) -> Effects {
    database(&format!(
        r#"{{"t":{{"info":[],"rows":[{{"t0":"text","q0":"{shown}","h0":"{bytes}"}}]}}}}"#
    ))
}

/// A text index over one text: the text, and the one segment of it.
fn index(text: &str, segment: &str) -> Effects {
    database(&format!(
        r#"{{"a_fts":{{"rows":[{{"q0":"'{text}'"}}]}},"a_fts_data":{{"rows":[{{"q0":"137438953473","q1":"X'{segment}'"}}]}}}}"#
    ))
}

fn database(tables: &str) -> Effects {
    let dump = format!(r#"{{"tables":{tables}}}"#);
    let mut run = run();
    let entry = Entry::Database {
        mode: 0o644,
        beside: Vec::new(),
        dump: json::parse(&dump).unwrap(),
    };
    run.tree.insert("home/a.db".to_owned(), entry);
    run
}

fn report(original: &Effects, port: &Effects) -> Vec<String> {
    let of = |run| normal::sections(run, &[], Vec::new());
    normal::report(&of(original), &of(port))
}

fn told(what: &str, original: &Effects, port: &Effects) {
    assert!(!report(original, port).is_empty(), "not told: {what}");
    assert!(report(original, original).is_empty(), "no rest: {what}");
}

pub fn hide_no_difference() {
    // A port is a place; the same digits inside a hash are not.
    let mut n = normal::Normalizer::new(vec![("45678".to_owned(), "<web>")]);
    assert_eq!(
        n.text("127.0.0.1:45678 X'AA45678F' 45678"),
        "127.0.0.1:<web> X'AA45678F' <web>"
    );
    told("a header", &asked("*/*", None), &asked("text/html", None));
    told(
        "a request cut short",
        &asked("*/*", None),
        &asked("*/*", Some("ended early")),
    );

    let (mut long, mut other) = (vec![0xffu8; 100], vec![0xffu8; 100]);
    (long[90], other[90]) = (1, 2);
    told(
        "the end of a binary file",
        &file("home/a.bin", &long),
        &file("home/a.bin", &other),
    );

    let ended = file("home/a", b"1\n");
    told("no newline at the end", &ended, &file("home/a", b"1"));
    told("a carriage return", &ended, &file("home/a", b"1\r\n"));

    // `quote` of SQLite shows both as `'a'`.
    told(
        "a text after a NUL",
        &row("'a'", "610062"),
        &row("'a'", "610063"),
    );

    // A segment repeats the text it is over: only a text with a random part excuses it.
    told(
        "a segment of a text index",
        &index("a fixed text", "00AA"),
        &index("a fixed text", "00AB"),
    );
    let random = "of task_0123abcd";
    assert_eq!(
        report(&index(random, "00AA"), &index(random, "00AB")),
        Vec::<String>::new()
    );
    told(
        "the hash of a file of the project",
        &row("'docs/GDD.md' | '0123456789abcdef' | 1", ""),
        &row("'docs/GDD.md' | '0123456789abcdee' | 1", ""),
    );
    told(
        "the hours that are left",
        &file("home/a", b"23h 59m left"),
        &file("home/a", b"22h 59m left"),
    );

    told(
        "a time without its milliseconds",
        &file("home/a", b"at 2027-01-01T00:00:00.000Z"),
        &file("home/a", b"at 2027-01-01T00:00:00Z"),
    );

    let backups = |second: &[u8]| {
        let mut run = file("home/a.bak-1798761600000", b"1");
        add(&mut run, "home/a.bak-1798761600001", second);
        run
    };
    told(
        "the second of two files named by the clock",
        &backups(b"2"),
        &backups(b"3"),
    );

    // The member that is expected to differ is on one line with one that is not.
    let lines = report(
        &file(METADATA, br#"{"nextIndex":1,"indexFormat":"hnswlib"}"#),
        &file(
            METADATA,
            br#"{"nextIndex":2,"indexFormat":"strada-exact-v1"}"#,
        ),
    );
    let left: Vec<String> = normal::against(lines, &expected::all())
        .into_iter()
        .filter(|line| !line.starts_with("expected and gone"))
        .collect();
    assert_eq!(left.len(), 2, "{left:?}");

    let twice = vec!["[log] only port: Preparing Strada build...".to_owned(); 2];
    let left = normal::against(twice, &expected::written());
    assert!(
        left.iter().any(|line| line.starts_with("[log]")),
        "a second line like an expected one is not told"
    );
}
