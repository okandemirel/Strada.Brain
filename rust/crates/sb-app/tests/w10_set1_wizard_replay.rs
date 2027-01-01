//! A whole setup over HTTP, as `rust/fixtures/sb-app/W10-SET1/record-wizard.ts` recorded it.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::string_slice)]

mod w10_set1_world;

use std::fs;

use sb_js::json::Value;
use w10_set1_world::{World, encoded, exchange, fixture, free_port, in_json, write};

fn get<'a>(value: &'a Value, key: &str) -> &'a Value {
    match value {
        Value::Object(o) => o.get(key).unwrap(),
        _ => panic!("no object"),
    }
}

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_string_lossy()
}

fn items(value: &Value) -> &[Value] {
    match value {
        Value::Array(items) => items,
        _ => panic!("no array"),
    }
}

#[test]
fn a_whole_setup() {
    let fixture = fixture("wizard");
    let mut world = World::new();
    let home = world.home.clone();
    for dir in ["Assets", "ProjectSettings", "Packages"] {
        fs::create_dir_all(format!("{home}/proj/{dir}")).unwrap();
    }
    write(
        format!("{home}/proj/ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.1f1\n",
    );
    write(
        format!("{home}/proj/Packages/manifest.json"),
        "{\"dependencies\":{}}\n",
    );
    for dir in ["Beta", "alpha", ".hidden"] {
        fs::create_dir_all(format!("{home}/plain/{dir}")).unwrap();
    }
    write(format!("{home}/plain/file.txt"), "x");
    world.dotenv(&text(get(&fixture, "existing")));

    let port = free_port();
    let here = |recorded: &str| {
        // A body of JSON holds the folder as JSON writes it.
        let (head, body) = match recorded.split_once("\r\n\r\n") {
            Some((head, body)) if body.starts_with('{') => {
                (head, Some(body.replace("<HOME>", &in_json(&home))))
            }
            _ => (recorded, None),
        };
        let mut request = head
            .replace("<HOME_IN_URL>", &encoded(&home))
            .replace("<HOME>", &home);
        if let Some(body) = body {
            request = format!("{request}\r\n\r\n{body}");
        }
        let request = request.replace("3999", &port.to_string());
        // The length stated is that of the body as sent here.
        match request.split_once("Content-Length: ") {
            Some((before, after)) => {
                let (_, rest) = after.split_once("\r\n").unwrap();
                // It is the last header, so what follows its line is the blank one.
                let body = rest.strip_prefix("\r\n").unwrap();
                format!("{before}Content-Length: {}\r\n{rest}", body.len())
            }
            None => request,
        }
    };
    let there = |got: &str| {
        got.replace(&in_json(&home), "<HOME>")
            .replace(&home, "<HOME>")
            .replace(&port.to_string(), "3999")
    };
    let wizard = world.wizard(world.deps(), port);
    let exchanges: Vec<(String, String, String)> = items(get(&fixture, "exchanges"))
        .iter()
        .map(|e| {
            (
                text(get(e, "name")),
                here(&text(get(e, "request"))),
                text(get(e, "response")),
            )
        })
        .collect();
    let got = {
        let (wizard, requests) = (wizard.clone(), exchanges.clone());
        sb_rt::run(async move {
            wizard.listen().await.unwrap();
            let mut got = Vec::new();
            for (_, request, _) in &requests {
                got.push(exchange(port, request).await);
            }
            wizard.shutdown().await;
            Ok::<_, ()>(got)
        })
        .unwrap()
        .unwrap()
    };

    let mut differing = Vec::new();
    for ((name, _, expected), got) in exchanges.iter().zip(&got) {
        // A body naming the home folder has the length of that folder's name.
        let comparable = |response: &str| {
            let (head, body) = response.split_once("\r\n\r\n").unwrap_or((response, ""));
            let body = if body.contains("<HOME>") {
                body.split_once("\r\n")
                    .map_or(body, |(_, rest)| rest)
                    .to_owned()
            } else {
                body.to_owned()
            };
            // hyper writes the length of a chunk in capitals, Node does not.
            let body: String = body
                .split_inclusive("\r\n")
                .map(|line| match line.strip_suffix("\r\n") {
                    Some(size)
                        if size.len() <= 4 && size.chars().all(|c| c.is_ascii_hexdigit()) =>
                    {
                        line.to_ascii_lowercase()
                    }
                    _ => line.to_owned(),
                })
                .collect();
            format!("{head}\r\n\r\n{body}")
        };
        let (mut expected, got) = (comparable(expected), comparable(&there(got)));
        // A known difference: hyper answers an HTTP/1.0 request as HTTP/1.0.
        if name == "an old client" {
            expected = expected
                .replace("HTTP/1.1 ", "HTTP/1.0 ")
                .replace("Connection: close\r\n", "");
        }
        if expected != got {
            differing.push(format!(
                "{name}\n  expected {expected:?}\n  got      {got:?}"
            ));
        }
    }
    assert!(differing.is_empty(), "{}", differing.join("\n"));
    assert_eq!(there(&world.env_file()), text(get(&fixture, "env")));
    let sink: Vec<(String, String)> = items(get(&fixture, "sink"))
        .iter()
        .map(|c| (text(get(c, "url")), text(get(c, "method"))))
        .collect();
    assert_eq!(*world.sink.requests.borrow(), sink);
    let printed: Vec<String> = world.printed.borrow().iter().map(|l| there(l)).collect();
    let recorded: Vec<String> = items(get(&fixture, "printed")).iter().map(text).collect();
    assert_eq!(printed, recorded);
}
