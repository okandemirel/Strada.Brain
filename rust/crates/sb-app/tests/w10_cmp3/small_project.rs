//! A small project with the framework in it: one message. Its index ends while the framework is
//! still being synced, so the prompt's framework section is written again at the first turn.

use sb_replay::shadow::Seed;

use super::run::{self, Ran};
use super::script::Web;
use super::world;

pub fn script() {
    let answers = world::answers(|_| Some("Recorded reply.".to_owned()));
    let bench = run::bench("small-project").with_sink(answers).unwrap();
    let web = world::free_port();
    let mut input = world::input(&bench, web, &[]);
    // The Strada project of W10-CMP1 without its 400 generated scripts.
    let small: Vec<(String, Seed)> = world::strada_project()
        .into_iter()
        .filter(|(name, _)| !name.contains("/Assets/Many/"))
        .collect();
    input.files.extend(small);
    run::compare(
        &bench,
        web,
        "small-project",
        &super::expected::all(),
        &[],
        |side| {
            let mut frames = Vec::new();
            let effects = bench.drive(&side, &input, |running| {
                running.wait_for("the boot's detached work", |r| {
                    let log = r.stdout();
                    log.contains("Framework knowledge section trimmed")
                        && log.matches("async init complete").count() >= 4
                })?;
                let mut client = Web::open(running, web)?;
                client.rest(running)?;
                client.say(&"Which module holds the player?".into(), "m1", running)?;
                client.until(running, "the answer", |f| f.contains("Recorded reply."))?;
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
