//! Runs a world and its steps, and reads what they did.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use sb_js::json::Value;

use super::{Trace, play};

/// What a scenario did: every event of every step after the setup.
pub struct Run(Vec<Vec<Value>>);

pub fn run(world: &str, steps: &str) -> Run {
    let input = sb_js::json::parse(&format!(r#"{{"world":{world},"steps":[{steps}]}}"#)).unwrap();
    let dir = sb_replay::TempDir::new().unwrap();
    let log = dir.join("log");
    sb_log::logger::create_logger_with_console("debug", &log, Box::new(std::io::sink())).unwrap();
    let trace = Trace::new(&log);
    let out = sb_rt::run(play(input, trace)).unwrap();
    let events = out
        .as_array()
        .unwrap()
        .iter()
        .skip(1)
        .flat_map(|step| step.get("trace").and_then(Value::as_array).unwrap())
        .map(|event| event.as_array().unwrap().to_vec())
        .collect();
    Run(events)
}

pub fn word(value: &Value) -> String {
    value
        .as_str()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

pub fn json(value: &Value) -> String {
    sb_js::json::stringify(value).unwrap()
}

impl Run {
    /// The replies of one kind, `text` or `markdown`.
    pub fn of(&self, kind: &str) -> Vec<String> {
        self.0
            .iter()
            .filter(|e| word(&e[0]) == kind)
            .map(|e| word(&e[2]))
            .collect()
    }

    pub fn texts(&self) -> Vec<String> {
        self.of("text")
    }

    pub fn markdowns(&self) -> Vec<String> {
        self.of("markdown")
    }

    pub fn replies(&self) -> Vec<String> {
        self.0
            .iter()
            .filter(|e| matches!(word(&e[0]).as_str(), "text" | "markdown"))
            .map(|e| word(&e[2]))
            .collect()
    }

    /// The arguments of each call of `name`, as JSON.
    pub fn calls(&self, name: &str) -> Vec<String> {
        self.0
            .iter()
            .filter(|e| word(&e[0]) == "call" && word(&e[1]) == name)
            .map(|e| json(&Value::from(e[2..].to_vec())))
            .collect()
    }

    /// The name of every call, a confirmation asked included.
    pub fn touched(&self) -> Vec<String> {
        self.0
            .iter()
            .filter_map(|e| match word(&e[0]).as_str() {
                "call" => Some(word(&e[1])),
                "confirm" => Some("confirm".to_owned()),
                _ => None,
            })
            .collect()
    }

    pub fn events(&self, kind: &str) -> Vec<Value> {
        self.0
            .iter()
            .filter(|e| word(&e[0]) == kind)
            .map(|e| e[1].clone())
            .collect()
    }
}

pub fn step(command: &str, args: &[&str], user: &str) -> String {
    step_in("chat-1", command, args, user, "")
}

pub fn step_in(chat: &str, command: &str, args: &[&str], user: &str, channel: &str) -> String {
    let mut out = sb_js::json::Object::new();
    out.insert("chat", chat);
    out.insert("command", command);
    out.insert(
        "args",
        args.iter().map(|a| Value::from(*a)).collect::<Vec<_>>(),
    );
    if !user.is_empty() {
        out.insert("user", user);
    }
    if !channel.is_empty() {
        out.insert("channel", channel);
    }
    json(&Value::Object(out))
}

pub fn has_all(text: &str, parts: &[&str]) {
    for part in parts {
        assert!(text.contains(part), "{part:?} is not in {text:?}");
    }
}
