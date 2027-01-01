//! A start home with work in flight, made by the original and stopped hard twice, which each
//! side then takes up: a campaign, a task whose answer never came, a deployment waiting for
//! approval, a command's question nobody answered, and a task parked for want of budget.

use std::cell::Cell;

use sb_replay::shadow::{Running, Seed, ShadowError};
use sb_replay::sink::{Body, Reply};

use super::campaign;
use super::run::{self, Ran};
use super::script::Web;
use super::world;

const HANG: &str = "Keep working on this.";

const GIT: &str = r#"#!/bin/sh
case "$*" in
  *--porcelain*) exit 0 ;;
  *--abbrev-ref*) echo main; exit 0 ;;
  *) exit 1 ;;
esac
"#;

fn said(running: &mut Running<'_>, line: &str) -> Result<(), ShadowError> {
    running.wait_for(line, |r| r.stdout().contains(line))
}

fn asked(running: &mut Running<'_>, part: &str) -> Result<(), ShadowError> {
    running.wait_for(part, |r| {
        r.requests()
            .iter()
            .any(|q| String::from_utf8_lossy(&q.body).contains(part))
    })
}

/// The confirmation's id in the frames, for the answer that comes too late.
fn confirm_id(frames: &[String]) -> String {
    frames
        .iter()
        .find_map(|f| f.split_once("\"confirmId\":\""))
        .and_then(|(_, rest)| rest.split_once('"'))
        .expect("a question")
        .0
        .to_owned()
}

pub fn script() {
    let bench = run::bench("inflight")
        .with_sink(move || {
            let mut answer = campaign::planner();
            Box::new(move |request| {
                let body = String::from_utf8_lossy(&request.body);
                if request.target.contains("chat") && body.contains(HANG) {
                    let mut reply = Reply::json(200, "{}");
                    // Longer than the process lives.
                    reply.body = Body::Paced(vec![(600_000, b"{}".to_vec())]);
                    return Some(reply);
                }
                answer(request)
            })
        })
        .unwrap();
    let web = world::free_port();
    let env = [
        ("DEPLOY_ENABLED", "true"),
        ("DEPLOY_SCRIPT_PATH", "deploy.sh"),
        ("DEPLOY_TEST_COMMAND", "true"),
        ("STRADA_DAEMON_INTERVAL_MS", "10000"),
        ("STRADA_DAEMON_DAILY_BUDGET", "5"),
    ];
    let files = |input: &mut sb_replay::shadow::Input| {
        input.args.push("--daemon".to_owned());
        input
            .files
            .push(("project/docs/GDD.md".to_owned(), Seed::text(campaign::GDD)));
        for (name, text) in [
            ("project/deploy.sh", "#!/bin/sh\nexit 0\n"),
            ("home/fakes/git", GIT),
        ] {
            input.files.push((
                name.to_owned(),
                Seed::File {
                    bytes: text.as_bytes().to_vec(),
                    mode: 0o755,
                },
            ));
        }
    };
    let mut first = world::input(&bench, web, &env);
    files(&mut first);
    let mut tight = env.to_vec();
    tight.push(("STRADA_BUDGET_DAILY_USD", "0.000001"));
    let mut second = world::input(&bench, web, &tight);
    second.args.push("--daemon".to_owned());

    let made = Cell::new(None);
    let make = || {
        let mut confirm = String::new();
        bench
            .drive(&world::original(), &first, |running| {
                let mut client = Web::open(running, web)?;
                client.rest(running)?;
                client.say(&"What does this project hold?".into(), "m1", running)?;
                client.rest(running)?;
                client.say(&campaign::TEXT.into(), "m2", running)?;
                asked(running, "You are a campaign planner")?;
                client.rest(running)?;
                client.say(&"/run echo invented".into(), "m3", running)?;
                client.until(running, "the question", |f| f.contains("\"confirmId\""))?;
                confirm = confirm_id(&client.frames);
                client.say(&HANG.into(), "m4", running)?;
                asked(running, HANG)?;
                said(running, "Deployment proposed")?;
                running.signal("-KILL")?;
                running.wait_for("the end", |r| r.stdout().len() > 0)?;
                Ok(())
            })
            .unwrap_or_else(|e| panic!("making, first run: {e}"));
        bench
            .drive_here(&world::original(), &second, None, |running| {
                let mut client = Web::open(running, web)?;
                client.rest(running)?;
                client.say(&"Count the scripts.".into(), "m5", running)?;
                said(running, "want of budget headroom")?;
                client.rest(running)?;
                running.signal("-KILL")?;
                Ok(())
            })
            .unwrap_or_else(|e| panic!("making, second run: {e}"));
        bench.snapshot("start").unwrap();
        confirm
    };
    // The original made the home: its schema is there before the port opens it, so what the
    // port's own stores leave out of a new home is not missing here. The vector index, which the
    // port writes over, stays a difference.
    let mut expected = super::expected::all();
    expected.retain(|(_, line, why)| {
        why.starts_with("W4-RET1") || *line == "Preparing Strada build..."
    });
    run::compare_live(&bench, web, "inflight", &expected, |side| {
        let confirm = made.take().unwrap_or_else(&make);
        made.set(Some(confirm.clone()));
        bench.restore("start").unwrap();
        let mut frames = Vec::new();
        let effects = bench.drive_here(&side, &first, None, |running| {
            let mut client = Web::open(running, web)?;
            client.rest(running)?;
            client.send(
                &format!(
                    r#"{{"type":"confirmation_response","confirmId":"{confirm}","option":"Yes"}}"#
                ),
                running,
            )?;
            client.rest(running)?;
            for (id, command) in [("m6", "/tasks"), ("m7", "/campaign"), ("m8", "/daemon")] {
                client.say(&command.into(), id, running)?;
                client.until(running, command, |f| f.contains(id))?;
                client.rest(running)?;
            }
            frames = client.frames;
            Ok(())
        });
        Ran {
            effects: effects.unwrap_or_else(|e| panic!("{e}")),
            frames,
        }
    });
}
