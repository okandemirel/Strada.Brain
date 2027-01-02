//! The line editor of the terminal wizard against what the original's `readline/promises`
//! interface wrote and answered for the same keys (unit W12-APP2, F220.3).

#![allow(clippy::unwrap_used)]

use sb_app::core::terminal_wizard::line_editor::{Editor, Screen};
use serde_json::{Value, json};

struct Recorder {
    columns: usize,
    events: Vec<(&'static str, String)>,
}

impl Screen for Recorder {
    fn write(&mut self, text: &str) {
        match self.events.last_mut() {
            Some(("write", written)) => written.push_str(text),
            _ => self.events.push(("write", text.to_owned())),
        }
    }

    fn columns(&self) -> Option<usize> {
        Some(self.columns)
    }

    fn line(&mut self, line: String, answers: bool) {
        self.events
            .push((if answers { "answer" } else { "line" }, line));
    }

    fn close(&mut self) {
        self.events.push(("close", String::new()));
    }

    fn suspend(&mut self) {}
}

/// What one case's steps write and answer, against what was recorded.
fn replay(case: &Value) {
    let name = case["name"].as_str().unwrap();
    let mut screen = Recorder {
        columns: usize::try_from(case["columns"].as_u64().unwrap()).unwrap(),
        events: Vec::new(),
    };
    let mut editor = Editor::new(case["dumb"].as_bool().unwrap());
    let mut now = 1000.0;
    let mut waiting = false;
    for (number, recorded) in case["steps"].as_array().unwrap().iter().enumerate() {
        let step = &recorded["step"];
        if let Some(prompt) = step["ask"].as_str() {
            if !waiting && !editor.closed() {
                waiting = true;
                editor.question(prompt, &mut screen);
            }
        } else if let Some(chunk) = step["type"].as_str() {
            editor.feed(chunk, now, &mut screen);
        } else if let Some(ms) = step["wait"].as_f64() {
            now += ms;
        } else if let Some(columns) = step["columns"].as_u64() {
            screen.columns = usize::try_from(columns).unwrap();
            editor.resize(&mut screen);
        } else {
            editor.end(&mut screen);
        }
        // The question's promise goes on after the whole chunk.
        if screen.events.iter().any(|(kind, _)| *kind == "answer") {
            waiting = false;
        }
        let events: Vec<Value> = screen
            .events
            .drain(..)
            .map(|(kind, text)| json!([kind, text]))
            .collect();
        // An answer reaches the script after everything the chunk wrote.
        let mut expected = recorded["events"].as_array().unwrap().clone();
        let mut got = events;
        for list in [&mut expected, &mut got] {
            order_answers_last(list);
        }
        assert_eq!(got, expected, "{name}, step {number}: {step}");
    }
}

/// The writes of a step joined, then its answers.
fn order_answers_last(events: &mut Vec<Value>) {
    let mut joined = String::new();
    let (mut rest, mut answers) = (Vec::new(), Vec::new());
    for event in events.drain(..) {
        if event[0] == "write" {
            joined.push_str(event[1].as_str().unwrap());
        } else if event[0] == "answer" {
            answers.push(event);
        } else {
            rest.push(event);
        }
    }
    events.push(json!(["write", joined]));
    events.append(&mut rest);
    events.append(&mut answers);
}

#[test]
fn the_editor_writes_and_answers_what_the_original_does() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-app/W12-APP2/editor.json");
    let cases: Vec<Value> =
        serde_json::from_str(&sb_replay::read_to_string(&path).unwrap()).unwrap();
    assert!(cases.len() > 80);
    cases.iter().for_each(replay);
}
