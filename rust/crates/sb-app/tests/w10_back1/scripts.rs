//! The scripts of the shadow run (`w10_cmp1_shadow.rs`), as things a chain or a kill can run.

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use sb_js::JsString;
use sb_replay::shadow::{Bench, Input, Running, ShadowError};
use sb_replay::sink::{Reply, Request, Responder};

use super::common::bench;
use super::script::Web;
use super::world;

/// The longest a held answer waits for its script.
const HELD: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Chat,
    Written,
    Project,
    Cancel,
    Delegation,
}

pub const KINDS: [Kind; 5] = [
    Kind::Chat,
    Kind::Written,
    Kind::Project,
    Kind::Cancel,
    Kind::Delegation,
];

/// Whether the held request arrived, and whether its answer may go out.
type Gate = Arc<(Mutex<(bool, bool)>, Condvar)>;

pub struct World {
    pub kind: Kind,
    pub bench: Bench,
    pub web: u16,
    pub input: Input,
    gate: Gate,
}

fn provider(kind: Kind, gate: Gate) -> impl Fn() -> Responder {
    const CALL: &str = r#"{"message":{"role":"assistant","content":"","tool_calls":[{"function":{"name":"delegate_analysis","arguments":{"task":"Count the scripts."}}}]},"done":true,"prompt_eval_count":10,"eval_count":3}"#;
    let answers = world::answers(|_| Some("Recorded reply.".to_owned()));
    move || {
        let (mut answer, mut first) = (answers(), true);
        let gate = Arc::clone(&gate);
        Box::new(move |request: &Request| {
            let chat = request.target.contains("chat");
            if kind == Kind::Cancel && chat && std::mem::take(&mut first) {
                let (state, turned) = &*gate;
                let mut now = state.lock().unwrap();
                now.0 = true;
                drop(turned.wait_timeout_while(now, HELD, |now| !now.1));
            }
            if kind == Kind::Delegation {
                let body = String::from_utf8_lossy(&request.body);
                if body.contains("Survey the project.")
                    && body.contains(r#""name":"delegate_analysis""#)
                    && body.matches(r#""role":"tool""#).count() < 2
                {
                    return Some(Reply::json(200, CALL));
                }
            }
            answer(request)
        })
    }
}

/// The message each turn of a kind sends.
fn message(kind: Kind, turn: usize) -> JsString {
    match kind {
        Kind::Written => {
            // Half a pair (a client may send one), a whole one, and a NUL.
            let mut text = JsString::from_units(vec![0xd83d, 0x20, 0xd83d, 0xde80, 0x20, 0]);
            text.push_str(&format!("\u{15f}ehir, question {turn}?"));
            text
        }
        Kind::Project => format!("Which module holds the player, {turn}?")
            .as_str()
            .into(),
        Kind::Delegation => format!("Survey the project. Round {turn}.").as_str().into(),
        Kind::Cancel => format!("Describe the project, {turn}.").as_str().into(),
        Kind::Chat => format!("Question {turn}?").as_str().into(),
    }
}

impl World {
    pub fn new(kind: Kind) -> World {
        let gate: Gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
        let bench = bench()
            .with_sink(provider(kind, Arc::clone(&gate)))
            .unwrap();
        let web = world::free_port();
        let env: &[(&str, &str)] = match kind {
            Kind::Delegation => &[
                ("MULTI_AGENT_ENABLED", "true"),
                ("TASK_DELEGATION_ENABLED", "true"),
            ],
            _ => &[],
        };
        // The start looks at the dashboard's port even with no dashboard: each world has its
        // own, so no other run on this machine holds it.
        let dashboard = world::free_port().to_string();
        let env: Vec<(&str, &str)> = env
            .iter()
            .copied()
            .chain([("DASHBOARD_PORT", dashboard.as_str())])
            .collect();
        let mut input = world::input(&bench, web, &env);
        if kind == Kind::Project {
            // The framework's two classes in one folder: the order in which two folders side by
            // side are listed is not the same in every run of Node.
            let project = world::strada_project().into_iter();
            input
                .files
                .extend(project.map(|(name, seed)| (name.replace("/ECS/", "/DI/"), seed)));
        }
        World {
            kind,
            bench,
            web,
            input,
            gate,
        }
    }

    /// A held answer may go out.
    pub fn release(&self) {
        self.gate.0.lock().unwrap().1 = true;
        self.gate.1.notify_all();
    }

    /// The daemon is ready to be told: its detached work of the boot is done.
    pub fn ready(&self, running: &mut Running<'_>) -> Result<(), ShadowError> {
        if self.kind == Kind::Project {
            running.wait_for("the boot's detached work", |r| {
                let log = r.stdout();
                log.contains("Framework knowledge section trimmed")
                    && log.matches("async init complete").count() >= 4
            })?;
        }
        Ok(())
    }

    /// One turn: the message of `turn` and everything it brings, then rest.
    pub fn act(&self, running: &mut Running<'_>, turn: usize) -> Result<Vec<String>, ShadowError> {
        *self.gate.0.lock().unwrap() = (false, false);
        self.ready(running)?;
        let mut client = Web::open(running, self.web)?;
        client.rest(running)?;
        let id = format!("m{turn}");
        client.say(&message(self.kind, turn), &id, running)?;
        if self.kind == Kind::Cancel {
            // Not `rest`: the sink answers nothing about its requests while it holds one.
            let gate = Arc::clone(&self.gate);
            running.wait_for("the held request", |_| gate.0.lock().unwrap().0)?;
            client.say(&"/cancel".into(), &format!("c{turn}"), running)?;
            client.until(running, "the cancel's answer", |f| f.contains("ancel"))?;
            self.gate.0.lock().unwrap().1 = true;
            self.gate.1.notify_all();
        } else {
            client.until(running, "the answer", |f| f.contains("Recorded reply."))?;
        }
        client.rest(running)?;
        Ok(client.frames)
    }
}
