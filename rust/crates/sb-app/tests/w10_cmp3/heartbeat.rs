//! A daemon with a file-watch trigger: the script writes the file, a tick fires the trigger, the
//! task it starts is answered by the sink.

use std::time::Duration;

use sb_replay::shadow::Seed;

use super::run::{self, Ran};
use super::script::Web;
use super::world;

const TRIGGERS: &str = "# Triggers\n\n### watch notes\n\n- type: file-watch\n- path: Notes\n- action: Summarize the new note.\n- debounce: 200\n";

pub fn script() {
    let answers = world::answers(|_| Some("Recorded reply.".to_owned()));
    let bench = run::bench("heartbeat").with_sink(answers).unwrap();
    let web = world::free_port();
    let mut input = world::input(
        &bench,
        web,
        &[
            ("STRADA_DAEMON_INTERVAL_MS", "10000"),
            ("STRADA_DAEMON_DAILY_BUDGET", "5"),
        ],
    );
    input.args.push("--daemon".to_owned());
    input
        .files
        .push(("home/.strada/Notes".to_owned(), Seed::Dir));
    input
        .files
        .push(("home/.strada/HEARTBEAT.md".to_owned(), Seed::text(TRIGGERS)));
    run::compare(
        &bench,
        web,
        "heartbeat",
        &super::expected::all(),
        &[],
        |side| {
            let mut frames = Vec::new();
            let effects = bench.drive(&side, &input, |running| {
                let mut client = Web::open(running, web)?;
                client.rest(running)?;
                std::thread::sleep(Duration::from_secs(1));
                std::fs::write(
                    format!("{}/home/.strada/Notes/first.md", bench.root()),
                    "An invented note.\n",
                )?;
                // The task's request to the provider, with its result still in the same tick.
                running.wait_for("the trigger's task", |r| {
                    r.requests().iter().any(|q| {
                        q.target.contains("chat")
                            && String::from_utf8_lossy(&q.body).contains("Summarize the new note.")
                    })
                })?;
                client.rest(running)?;
                frames = client.frames;
                Ok(())
            });
            Ran {
                effects: effects.unwrap_or_else(|e| panic!("{e}")),
                frames,
            }
        },
    );
}
