//! The sink over a plain socket: what it sends, byte for byte, and what it keeps.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use sb_replay::sink::{Body, Reply, Request, Sink, cassette, script};

const CASSETTE: &str = r#"{"exchanges":[
  {"method":"POST","path":"/v1/a","body":{"n":1}},
  {"method":"POST","path":"/v1/a","status":429,"headers":{"retry-after":"2"},"body":"slow down"},
  {"method":"GET","path":"/v1/b?x=1","chunks":["data: on","e\n\n"]},
  {"method":"GET","path":"/v1/c","chunks":["data: half"],"broken":true}
]}"#;

fn ask(sink: &Sink, request: &str) -> String {
    let address = sink.origin().replace("http://", "");
    let mut stream = TcpStream::connect(address).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

// A length in bytes is what the header wants.
#[allow(clippy::disallowed_methods)]
fn post(sink: &Sink, body: &str) -> String {
    ask(
        sink,
        &format!(
            "POST /v1/a HTTP/1.1\r\nHost: x\r\nX-Try: 1\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    )
}

#[test]
fn answers_from_the_cassette_in_order_and_keeps_what_was_sent() {
    let sink = Sink::start(script(cassette(CASSETTE).unwrap())).unwrap();
    assert_eq!(
        post(&sink, "first"),
        "HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length: 7\r\n\r\n{\"n\":1}"
    );
    assert_eq!(
        post(&sink, "second"),
        "HTTP/1.1 429 Too Many Requests\r\nretry-after: 2\r\nconnection: close\r\n\
         content-length: 9\r\n\r\nslow down"
    );
    // Both exchanges are given: a third call is one nobody expected.
    assert!(post(&sink, "third").starts_with("HTTP/1.1 599 "));
    let log = sink.take();
    let kept: Vec<(&str, bool)> = log
        .iter()
        .map(|r| (std::str::from_utf8(&r.body).unwrap(), r.scripted))
        .collect();
    assert_eq!(kept, [("first", true), ("second", true), ("third", false)]);
    assert_eq!(
        (log[0].method.as_str(), log[0].target.as_str()),
        ("POST", "/v1/a")
    );
    assert_eq!(log[0].header("x-try"), Some("1"));
    assert_eq!(sink.take(), []);
}

#[test]
fn streams_each_piece_as_a_chunk_and_drops_a_broken_one() {
    let sink = Sink::start(script(cassette(CASSETTE).unwrap())).unwrap();
    assert_eq!(
        ask(&sink, "GET /v1/b?x=1 HTTP/1.1\r\n\r\n"),
        "HTTP/1.1 200 OK\r\nconnection: close\r\ntransfer-encoding: chunked\r\n\r\n\
         8\r\ndata: on\r\n3\r\ne\n\n\r\n0\r\n\r\n"
    );
    // No last chunk: the client sees the stream fail, not end.
    assert_eq!(
        ask(&sink, "GET /v1/c HTTP/1.1\r\n\r\n"),
        "HTTP/1.1 200 OK\r\nconnection: close\r\ntransfer-encoding: chunked\r\n\r\n\
         a\r\ndata: half\r\n"
    );
}

#[test]
fn reads_a_chunked_request_and_answers_by_a_rule() {
    let sink = Sink::start(Box::new(|request: &Request| {
        Some(Reply {
            status: 200,
            headers: Vec::new(),
            body: Body::Whole(request.body.to_ascii_uppercase()),
        })
    }))
    .unwrap();
    let answer = ask(
        &sink,
        "POST /x HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n",
    );
    assert!(answer.ends_with("\r\n\r\nABCDE"), "{answer}");
    sink.reset(script(Vec::new()));
    assert!(ask(&sink, "GET / HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 599 "));
    assert_eq!(sink.take().len(), 1);
}

#[test]
fn a_cassette_without_an_answer_is_refused() {
    let error = cassette(r#"{"exchanges":[{"method":"GET","path":"/"}]}"#).unwrap_err();
    assert!(
        error.to_string().contains("exchange 0: wants one of"),
        "{error}"
    );
}

#[test]
fn keeps_a_request_nobody_waited_for() {
    let sink = Sink::start(script(Vec::new())).unwrap();
    for i in 0..50 {
        let mut stream = TcpStream::connect(sink.origin().replace("http://", "")).unwrap();
        write!(stream, "GET /{i} HTTP/1.1\r\n\r\n").unwrap();
        drop(stream);
        let log = sink.take();
        assert_eq!(log.len(), 1, "{i}");
    }
}

/// Sends what is given and waits for the server to have done with the connection, whatever it
/// answers: a refused request may end in a reset.
fn send(sink: &Sink, request: &[u8]) -> String {
    let mut stream = connect(sink);
    let _ = stream.write_all(request);
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer);
    String::from_utf8_lossy(&answer).into_owned()
}

fn connect(sink: &Sink) -> TcpStream {
    TcpStream::connect(sink.origin().replace("http://", "")).unwrap()
}

#[test]
fn a_request_the_sink_cannot_read_is_in_the_log() {
    let long = "x".repeat(70 * 1024);
    let many = "X-A: 1\r\n".repeat(201);
    let broken = [
        format!("GET /long HTTP/1.1\r\nX-Long: {long}\r\n\r\n"),
        format!("GET /many HTTP/1.1\r\n{many}\r\n"),
        "POST /negative HTTP/1.1\r\nContent-Length: -1\r\n\r\n".to_owned(),
        "POST /large HTTP/1.1\r\nContent-Length: 68157440\r\n\r\n".to_owned(),
        "POST /chunk HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\nfffffffffffffffff\r\n"
            .to_owned(),
        "POST /short HTTP/1.1\r\nContent-Length: 9\r\n\r\nabc".to_owned(),
        "hello\r\n\r\n".to_owned(),
    ];
    let sink = Sink::start(script(Vec::new())).unwrap();
    for request in &broken {
        send(&sink, request.as_bytes());
        let log = sink.take();
        let said: String = request.chars().take(40).collect();
        assert_eq!(log.len(), 1, "{said}");
        assert!(!log[0].scripted, "{said}");
    }
}

#[test]
fn chunked_is_read_whatever_its_capitals() {
    let sink = Sink::start(script(Vec::new())).unwrap();
    send(
        &sink,
        b"POST /x HTTP/1.1\r\nTransfer-Encoding: Chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n",
    );
    assert_eq!(sink.take()[0].body, b"abc");
}

#[test]
fn header_bytes_that_differ_are_logged_apart() {
    let sink = Sink::start(script(Vec::new())).unwrap();
    for byte in [0xe9, 0xe8] {
        let request = [
            b"GET / HTTP/1.1\r\nX-Name: ".as_slice(),
            &[byte],
            b"\r\n\r\n",
        ]
        .concat();
        send(&sink, &request);
    }
    let log = sink.take();
    assert_ne!(log[0].header("x-name"), log[1].header("x-name"));
}

#[test]
fn the_log_is_in_the_order_the_connections_were_made() {
    let sink = Sink::start(script(Vec::new())).unwrap();
    let mut first = connect(&sink);
    write!(first, "GET /a HTTP/1.1\r\n").unwrap();
    send(&sink, b"GET /b HTTP/1.1\r\n\r\n");
    write!(first, "\r\n").unwrap();
    let targets: Vec<String> = sink.take().into_iter().map(|r| r.target).collect();
    assert_eq!(targets, ["/a", "/b"]);
}

#[test]
fn a_request_the_responder_panics_on_is_in_the_log() {
    let sink = Sink::start(Box::new(|_: &Request| panic!("planted"))).unwrap();
    send(&sink, b"GET /x HTTP/1.1\r\n\r\n");
    let log = sink.take();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].target, "/x");
}

#[test]
fn a_request_half_sent_is_in_the_log_when_the_sink_gives_it_up() {
    let patience = Duration::from_millis(300);
    let sink = Sink::start_patient(script(Vec::new()), patience).unwrap();
    let mut half = connect(&sink);
    write!(half, "POST /half HTTP/1.1\r\nContent-Length: 9\r\n\r\nabc").unwrap();
    // A connection that asks nothing is no request, however long it stays.
    let _silent = connect(&sink);
    let started = Instant::now();
    let log = sink.take();
    assert!(started.elapsed() < Duration::from_secs(20));
    assert_eq!(log.len(), 1, "{log:?}");
    assert_eq!(log[0].rejected.as_deref(), Some("not finished"), "{log:?}");
}
