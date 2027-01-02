//! Rows only the Rust daemon wrote (a task, a campaign, an instinct, a session with its vector
//! index entry), read and continued by the Node daemon, beside the original alone.

use sb_js::json::Value;
use sb_replay::shadow::{Bench, Effects, Input, Running, Seed, ShadowError};
use sb_replay::sink::{Reply, Request};

use super::common::{Engine, bench};
use super::script::Web;
use super::{compare, world};

/// A step of the chain: who runs and what the user says. `<task>` stands for the oldest task
/// an earlier step left.
struct Step {
    author: bool,
    says: &'static [&'static str],
}

/// A task that reads files: what the learning store makes a workflow rule of.
pub const NOTES: &str = "Read the notes of the project.";

/// The author writes in two starts, the second of which learns from the first. The original
/// then reads, and does the same task again.
const STEPS: [Step; 4] = [
    Step {
        author: true,
        says: &[
            "Question 0?",
            NOTES,
            "Build a game where a fox collects lanterns across floating islands.",
        ],
    },
    Step {
        author: true,
        says: &[],
    },
    Step {
        author: false,
        says: &["/status <task>", "/campaign", "/campaign cancel", NOTES],
    },
    Step {
        author: false,
        says: &[],
    },
];

/// The sink: the notes task reads two files, one of them not there, then answers.
pub fn provider() -> impl Fn() -> sb_replay::sink::Responder {
    let answers = world::answers(|_| Some("Recorded reply.".to_owned()));
    move || {
        let mut answer = answers();
        Box::new(move |request: &Request| {
            let body = String::from_utf8_lossy(&request.body);
            // Only the task itself may call a tool, not what is asked about its text.
            if body.contains(NOTES) && body.contains(r#""name":"file_read""#) {
                let path = match body.matches(r#""role":"tool""#).count() {
                    0 => Some("notes-missing.txt"),
                    1 => Some("notes.txt"),
                    _ => None,
                };
                if let Some(path) = path {
                    return Some(Reply::json(
                        200,
                        &format!(
                            r#"{{"message":{{"role":"assistant","content":"","tool_calls":[{{"function":{{"name":"file_read","arguments":{{"path":"{path}"}}}}}}]}},"done":true,"prompt_eval_count":10,"eval_count":3}}"#
                        ),
                    ));
                }
            }
            answer(request)
        })
    }
}

/// What a browser keeps: its identity.
#[derive(Default)]
struct Browser(Option<(String, String)>);

fn member(frame: &str, name: &str) -> Option<String> {
    let Ok(value) = sb_js::json::parse(frame) else {
        return None;
    };
    let Value::Object(object) = &value else {
        return None;
    };
    match object.get(name) {
        Some(Value::String(found)) => Some(found.to_string_lossy()),
        _ => None,
    }
}

impl Browser {
    fn say(
        &mut self,
        running: &mut Running<'_>,
        web: u16,
        texts: &[String],
        step: usize,
    ) -> Result<Vec<String>, ShadowError> {
        let init = match &self.0 {
            Some((id, token)) => format!(
                r#"{{"type":"session_init","profileId":{},"profileToken":{}}}"#,
                world::quoted(id),
                world::quoted(token)
            ),
            None => r#"{"type":"session_init"}"#.to_owned(),
        };
        let mut client = Web::open_as(running, web, &init)?;
        client.rest(running)?;
        let known = client
            .frames
            .iter()
            .find_map(|frame| Some((member(frame, "profileId")?, member(frame, "profileToken")?)));
        self.0 = self.0.take().or(known);
        for (i, text) in texts.iter().enumerate() {
            client.say(&text.as_str().into(), &format!("s{step}m{i}"), running)?;
            client.rest(running)?;
        }
        Ok(client.frames)
    }
}

fn oldest_task(bench: &Bench) -> String {
    let file = format!("{}/home/memory/tasks.db", bench.root());
    let connection = sb_sqlite::open_database(&file).unwrap();
    let rows = sb_sqlite::all(
        &connection,
        "SELECT id FROM tasks ORDER BY created_at, rowid LIMIT 1",
        &[],
    )
    .unwrap();
    match rows.first().and_then(|row| row.get("id")) {
        Some(Value::String(id)) => id.to_string_lossy(),
        _ => panic!("the first step left no task in {file}"),
    }
}

/// The world of a daemon whose project holds the notes the task reads.
pub fn input(bench: &Bench, web: u16) -> Input {
    let mut input = world::input(bench, web, &[]);
    input.files.push((
        "project/notes.txt".to_owned(),
        Seed::text("The lantern prefab lives under Assets/Art.\n"),
    ));
    input
}

/// The four steps with `author` writing and the original reading.
fn steps(author: Engine) -> (u16, Bench, Vec<(Effects, Vec<String>)>) {
    let bench = bench().with_sink(provider()).unwrap();
    let web = world::free_port();
    let input = input(&bench, web);
    let mut browser = Browser::default();
    let mut out = Vec::new();
    for (number, step) in STEPS.iter().enumerate() {
        let engine = if step.author { author } else { Engine::Node };
        let side = engine.side();
        let mut frames = Vec::new();
        let script = |running: &mut Running<'_>| {
            let texts: Vec<String> = step
                .says
                .iter()
                .map(|text| match text.contains("<task>") {
                    true => text.replace("<task>", &oldest_task(&bench)),
                    false => (*text).to_owned(),
                })
                .collect();
            frames = browser.say(running, web, &texts, number)?;
            Ok(())
        };
        let effects = if number == 0 {
            bench.drive(&side, &input, script)
        } else {
            bench.drive_here(&side, &input, None, script)
        }
        .unwrap_or_else(|e| panic!("step {number} ({}): {e}", engine.name()));
        let unsound = super::whole::unsound(&bench.root());
        assert!(
            unsound.is_empty(),
            "step {number} ({}): {unsound:?}",
            engine.name()
        );
        out.push((effects, frames));
    }
    (web, bench, out)
}

/// A frame of the chat that answers, without what each run draws for itself.
fn said(frames: &[String]) -> Vec<String> {
    let mut drawn = sb_js::Regex::new(
        r"task_[0-9a-f]+|campaign_[0-9]+_[0-9a-z]+|[0-9]+(s|m|ms) ago",
        "g",
    )
    .unwrap();
    frames
        .iter()
        .filter(|f| f.starts_with(r#"{"type":"markdown""#) || f.starts_with(r#"{"type":"text""#))
        .filter_map(|f| member(f, "text"))
        .filter(|text| !text.contains("*System Status*"))
        .map(|text| drawn.replace_with(&text, |_| "<drawn>".to_owned()).unwrap())
        .collect()
}

/// The lines of the first step's stores that a row of each kind stands in.
fn assert_written(stores: &compare::Stores) {
    for (kind, section, holds) in [
        ("task", "home/memory/tasks.db rows tasks", "'Question 0?'"),
        (
            "campaign",
            "home/memory/campaigns.db rows campaigns",
            "'drafting-gdd'",
        ),
        (
            "instinct",
            "home/memory/learning.db rows instincts",
            "'workflow_pattern'",
        ),
        (
            "session",
            "home/memory/agentdb/memory.db rows memories",
            "[user] Question 0?",
        ),
        ("vector", "home/memory/agentdb/hnsw/vectors.f64", ""),
    ] {
        let lines = stores.get(section).map(Vec::as_slice).unwrap_or_default();
        assert!(
            lines.iter().any(|line| line.contains(holds)),
            "no {kind} in [{section}]: {lines:?}"
        );
    }
}

pub fn all() {
    let mut sides = Vec::new();
    for author in [Engine::Node, Engine::Rust] {
        let (web, bench, steps) = steps(author);
        // While the author writes, the two engines' files differ where the port leaves a table
        // out. Once the original has started on them, nothing may.
        let stores: Vec<_> = steps
            .iter()
            .enumerate()
            .map(|(step, (effects, _))| {
                compare::related(effects, &bench, web, |name, line| {
                    let difference = format!("[{name}] only first: {line}");
                    step < 2
                        && (compare::of_a_left_out_table(&difference)
                            || compare::of_the_vector_index(&difference))
                })
            })
            .collect();
        // The rows the author left, as its second start ends.
        if let Some(written) = stores.get(1) {
            assert_written(written);
        }
        let replies: Vec<Vec<String>> = steps.iter().map(|(_, frames)| said(frames)).collect();
        let read = replies.get(2).cloned().unwrap_or_default();
        for expected in ["Status: completed", "drafting-gdd", "Campaign cancelled"] {
            assert!(
                read.iter().any(|text| text.contains(expected)),
                "{author:?}: the original never said {expected:?}: {read:?}"
            );
        }
        // The original does the task again and finds the rule already there: the one row the
        // author wrote, and no second one.
        let rules: Vec<usize> = stores
            .iter()
            .map(|stores| {
                stores
                    .get("home/memory/learning.db rows instincts")
                    .map_or(0, |rows| {
                        rows.iter()
                            .filter(|row| row.contains("'workflow_pattern'"))
                            .count()
                    })
            })
            .collect();
        assert_eq!(
            rules.get(1..),
            Some(&[1, 1, 1][..]),
            "{author:?}: {rules:?}"
        );
        sides.push((replies, stores));
    }
    let mut wrong = Vec::new();
    for step in [2, 3] {
        let (node, port) = (sides[0].0.get(step), sides[1].0.get(step));
        if node != port {
            wrong.push(format!(
                "step {step}: the original read its own rows as {node:?} and the port's as {port:?}"
            ));
        }
    }
    for (step, (node, rust)) in sides[0].1.iter().zip(&sides[1].1).enumerate() {
        let mut stores = compare::differences(node, rust);
        // A section only a left-out table makes is gone from one side altogether.
        if step < 2 {
            stores.retain(|d| !compare::of_a_left_out_table(d) && !compare::of_the_vector_index(d));
        }
        println!("== step {step}: {} differences of the stores", stores.len());
        wrong.extend(stores);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
