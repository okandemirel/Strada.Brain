//! A small project with the framework in it: one message. Two things the boot does not wait for
//! race in both daemons: the sync of the framework and the project's first index. Where the sync
//! ends first, the prompt's framework section is written again at the first turn; where the index
//! does, once. The Linux recording is of the first. macOS has either, from run to run, so there
//! the sync's clone is made to wait and the index ends first.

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
    if !super::anchor::of_this_system() {
        clone_waits(&mut input.files);
    }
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

/// The fake `git` of the sync, its clone five seconds late: far past the index of this project.
fn clone_waits(files: &mut [(String, Seed)]) {
    const CLONE: &str = "if [ \"$1\" = clone ]; then\n";
    let git = files.iter_mut().find(|(name, _)| name == "home/fakes/git");
    let Some((_, Seed::File { bytes, .. })) = git else {
        panic!("no fake git among the files");
    };
    let text = std::str::from_utf8(bytes).expect("a script");
    assert!(text.contains(CLONE), "the fake git clones elsewhere");
    *bytes = text
        .replace(CLONE, &format!("{CLONE}  sleep 5\n"))
        .into_bytes();
}
