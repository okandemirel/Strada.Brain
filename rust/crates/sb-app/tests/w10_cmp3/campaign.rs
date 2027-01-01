//! A campaign from the design document in the project: the intake, the planner's ladder, the
//! milestone tasks and their gates, as far as a machine without Unity takes it.

use sb_replay::shadow::Seed;
use sb_replay::sink::Reply;

use super::run::{self, Ran};
use super::script::Web;
use super::world;

const GDD: &str = "# Invented Game\n\n## Core Loop\n\nThe player collects coins on one screen.\n\n## Scoring\n\nEach coin adds one point, shown at the top.\n";

const PLAN: &str = r#"{"milestones":[{"title":"Sprint A — coins on a screen","prompt":"Create the scene with one player and coins that can be collected.","coveredSections":["Core Loop"],"deliverables":["a playable scene"]},{"title":"Sprint B — score and delivery","prompt":"Add a score text that counts the coins, then write the delivery report.","coveredSections":["Scoring"],"deliverables":["a score text","a delivery report"]}],"excluded":[]}"#;

const TEXT: &str = "Build the game described in docs/GDD.md";

pub fn script() {
    let answers = world::answers(|_| Some("Recorded reply.".to_owned()));
    let bench = run::bench("campaign")
        .with_sink(move || {
            let mut answer = answers();
            Box::new(move |request| {
                let body = String::from_utf8_lossy(&request.body);
                if request.target.contains("chat") && body.contains("You are a campaign planner") {
                    let message = format!(
                        r#"{{"role":"assistant","content":{}}}"#,
                        world::quoted(PLAN)
                    );
                    return Some(Reply::json(
                        200,
                        &format!(
                            r#"{{"message":{message},"done":true,"prompt_eval_count":10,"eval_count":3,"choices":[{{"index":0,"message":{message},"finish_reason":"stop"}}]}}"#
                        ),
                    ));
                }
                answer(request)
            })
        })
        .unwrap();
    let web = world::free_port();
    let mut input = world::input(&bench, web, &[]);
    input
        .files
        .push(("project/docs/GDD.md".to_owned(), Seed::text(GDD)));
    run::compare(
        &bench,
        web,
        "campaign",
        &super::expected::all(),
        &[],
        |side| {
            let mut frames = Vec::new();
            let effects = bench.drive(&side, &input, |running| {
                let mut client = Web::open(running, web)?;
                client.rest(running)?;
                client.say(&TEXT.into(), "m1", running)?;
                running.wait_for("the planner's request", |r| {
                    r.requests().iter().any(|q| {
                        String::from_utf8_lossy(&q.body).contains("You are a campaign planner")
                    })
                })?;
                client.rest(running)?;
                client.say(&"/campaign".into(), "m2", running)?;
                client.until(running, "the status", |f| f.contains("m2"))?;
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
