//! `/goal` with a plan of two dependent steps: the decomposition, the supervisor's two nodes and
//! what it says when it is done.

use sb_replay::sink::Reply;

use super::run::{self, Ran};
use super::script::Web;
use super::world;

const PLAN: &str = r#"{"nodes":[{"id":"s1","task":"Write the note Assets/layout.md that describes the project layout","dependsOn":[]},{"id":"s2","task":"Check that Assets/layout.md names every folder of the project","dependsOn":["s1"]}]}"#;

// Long and of several parts, which the task classifier rates complex: the supervisor takes it.
const TEXT: &str = "/goal Add a weather service, its config and two tests, then refactor the architecture so that every system in the project uses it, and verify the whole project afterwards.";

pub fn script() {
    let answers = world::answers(|_| Some("Recorded reply.".to_owned()));
    let bench = run::bench("goal")
        .with_sink(move || {
            let mut answer = answers();
            Box::new(move |request| {
                let body = String::from_utf8_lossy(&request.body);
                if request.target.contains("chat") && body.contains("Decompose this task into sub-goals")
                {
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
    let input = world::input(&bench, web, &[]);
    run::compare(&bench, web, "goal", &super::expected::all(), &[], |side| {
        let mut frames = Vec::new();
        let effects = bench.drive(&side, &input, |running| {
            let mut client = Web::open(running, web)?;
            client.rest(running)?;
            client.say(&TEXT.into(), "m1", running)?;
            client.until(running, "the submission", |f| f.contains("Goal submitted"))?;
            running.wait_for("the plan's request", |r| {
                r.requests().iter().any(|q| {
                    String::from_utf8_lossy(&q.body).contains("Decompose this task into sub-goals")
                })
            })?;
            // The run retries at once until its plans bring nothing new, and then waits: a
            // loaded machine looks quiet long before that.
            client.until(running, "the last report", |f| {
                f.contains("fresh plans produced nothing new")
            })?;
            client.rest(running)?;
            frames = client.frames;
            // Where a running task says how far it is goes by the clock. The campaign script
            // holds its answer back and compares that; a run this long has many such places.
            frames.retain(|f| !f.contains(r#""type":"stream_"#));
            Ok(())
        });
        Ran {
            effects: effects.unwrap_or_else(|e| panic!("{e}")),
            frames,
        }
    });
}
