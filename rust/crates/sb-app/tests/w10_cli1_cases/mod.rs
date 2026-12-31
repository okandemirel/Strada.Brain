//! A command run in a home of its own, and what it left.

use sb_js::json::{Object, Value, parse, stringify};

use crate::w10_cli1_world::observe;

/// What the command wrote, how it left and what it asked.
pub struct Ran {
    pub stdout: String,
    pub stderr: String,
    pub code: f64,
    pub requests: Vec<Asked>,
    /// What the progress stream got, and how often Ctrl-C was let go.
    pub progress: Vec<String>,
    pub disposed: f64,
}

/// One request the dashboard got.
pub struct Asked {
    pub line: String,
    pub bearer: Option<String>,
    pub operator: Option<String>,
    pub content_type: Option<String>,
    pub body: String,
}

impl Ran {
    pub fn both(&self) -> String {
        format!("{}\n{}", self.stdout, self.stderr)
    }

    pub fn lines(&self) -> Vec<&str> {
        self.requests.iter().map(|r| r.line.as_str()).collect()
    }

    pub fn bodies(&self) -> Vec<&str> {
        self.requests.iter().map(|r| r.body.as_str()).collect()
    }

    /// Exit code 0 and nothing on stderr.
    pub fn clean(&self) {
        assert_eq!((self.stderr.as_str(), self.code), ("", 0.0));
    }

    /// Exit code 1, nothing on stdout.
    pub fn refused(&self, stderr: &str) {
        assert_eq!(
            (self.stdout.as_str(), self.stderr.as_str(), self.code),
            ("", stderr, 1.0)
        );
    }
}

pub fn json(text: &str) -> Value {
    parse(text).unwrap()
}

pub fn words(argv: &[&str]) -> Value {
    argv.iter()
        .map(|w| Value::from(*w))
        .collect::<Vec<_>>()
        .into()
}

fn said(result: &Value, key: &str) -> String {
    let text = result.get(key).and_then(Value::as_str).unwrap();
    let text = text.to_string_lossy();
    text.strip_suffix('\n').unwrap_or(&text).to_owned()
}

pub fn ran(result: &Value) -> Ran {
    let requests = result.get("requests").and_then(Value::as_array).unwrap();
    let requests = requests
        .iter()
        .map(|line| {
            let line = line.as_array().unwrap();
            let at = |i: usize| line[i].as_str().map(sb_js::JsString::to_string_lossy);
            Asked {
                line: at(0).unwrap(),
                bearer: at(1),
                operator: at(2),
                content_type: at(3),
                body: at(4).unwrap(),
            }
        })
        .collect();
    Ran {
        stdout: said(result, "stdout"),
        stderr: said(result, "stderr"),
        code: result.get("code").and_then(Value::as_number).unwrap(),
        requests,
        progress: result
            .get("progress")
            .and_then(Value::as_array)
            .unwrap_or_default()
            .iter()
            .map(|w| w.as_str().unwrap().to_string_lossy())
            .collect(),
        disposed: result
            .get("disposed")
            .and_then(Value::as_number)
            .unwrap_or_default(),
    }
}

/// A case's setup: the command and the members `more` adds.
pub fn setup(argv: &[&str], more: &[(&str, Value)]) -> Value {
    let mut setup = Object::new();
    setup.insert("argv", words(argv));
    for (key, value) in more {
        setup.insert(*key, value.clone());
    }
    Value::Object(setup)
}

pub fn command(argv: &[&str], more: &[(&str, Value)]) -> Ran {
    ran(&observe(&setup(argv, more), |_| {}))
}

/// An answer of the dashboard: status and body.
pub fn answer(status: u32, body: &str) -> String {
    format!(r#"{{"status":{status},"body":{body}}}"#)
}

/// The dashboard's table: each route and its answers in order.
pub fn routes(table: &[(&str, &[String])]) -> Value {
    let members: Vec<String> = table
        .iter()
        .map(|(route, answers)| {
            let route = stringify(&Value::from(*route)).unwrap();
            format!("{route}:[{}]", answers.join(","))
        })
        .collect();
    json(&format!("{{{}}}", members.join(",")))
}

/// `strada daemon <argv>` in a shell, with a running Strada answering by `table`.
pub fn daemon_with(argv: &[&str], table: &[(&str, &[String])], more: &[(&str, Value)]) -> Ran {
    let mut all = vec![
        ("dashboard", routes(table)),
        ("credential", Value::from("ok")),
        // The original's `quickWait`: a captured stream that is no terminal.
        ("progressTty", Value::Bool(false)),
    ];
    all.extend(more.iter().cloned());
    let mut full = vec!["daemon"];
    full.extend(argv);
    command(&full, &all)
}

pub fn daemon(argv: &[&str], table: &[(&str, &[String])]) -> Ran {
    daemon_with(argv, table, &[])
}

/// `strada daemon <argv>` with one route answering 200.
pub fn daemon_ok(argv: &[&str], route: &str, body: &str) -> Ran {
    daemon(argv, &[(route, &[answer(200, body)])])
}

/// `strada daemon <argv>` in an install with no way to the runtime.
pub fn daemon_alone(argv: &[&str]) -> Ran {
    let mut full = vec!["daemon"];
    full.extend(argv);
    command(&full, &[])
}
