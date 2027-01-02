//! W10-CMP1: both daemons on the same inputs. The original runs `src/index.ts`, the port this
//! test binary, which then is the daemon. Needs `node` and the repository's `node_modules`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

#[cfg(unix)]
#[path = "w10_cmp3/anchor.rs"]
mod anchor;
#[cfg(unix)]
#[path = "w10_cmp1/expected.rs"]
mod expected;
#[cfg(unix)]
#[path = "w10_cmp1/normal.rs"]
mod normal;
#[cfg(unix)]
#[path = "w10_cmp1/rules.rs"]
mod rules;
#[cfg(unix)]
#[path = "w10_cmp1/script.rs"]
mod script;
#[cfg(unix)]
#[path = "w10_cmp1/world.rs"]
mod world;

#[cfg(unix)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if std::env::var_os(world::DAEMON).is_some() {
        // The install the original is told of by `STRADA_INSTALL_ROOT`.
        let install = std::env::var("STRADA_INSTALL_ROOT").expect("an install root");
        let code = sb_app::index::run(&install, &args, Default::default());
        std::process::exit(i32::from(code));
    }
    rules::hide_no_difference();
    run::chat_turn();
    run::chat_turn_on_a_written_home();
    run::chat_turn_on_a_strada_project();
    run::task_cancelled_while_the_provider_thinks();
    run::delegation();
}

#[cfg(not(unix))]
fn main() {}

#[cfg(unix)]
mod run {
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;

    use sb_js::JsString;
    use sb_js::json::Value;
    use sb_replay::shadow::{Bench, Effects, Seed, Side};
    use sb_replay::sink::Reply;

    use sb_replay::shadow::{Running, ShadowError};

    use super::script::Web;
    use super::world;

    /// The longest a held answer waits for its script.
    const HELD: Duration = Duration::from_secs(120);

    /// One folder per script, so that a run has the paths of its recording (W10-CMP3).
    pub fn bench(name: &str) -> Bench {
        let mut bench = Bench::at(&format!("/tmp/sb-cmp/{name}")).unwrap();
        // A boot alone takes half a minute on 3 processors at load 50 (W12-CMP4).
        bench.patience = std::time::Duration::from_secs(420);
        bench.with_databases(Box::new(|file| {
            let connection = sb_sqlite::open_database(file).map_err(|e| e.to_string())?;
            sb_replay::schema::dump(|sql| {
                sb_sqlite::all(&connection, sql, &[])
                    .map(|rows| rows.into_iter().map(Value::Object).collect())
                    .map_err(|e| e.to_string())
            })
        }))
    }

    /// One message and its answer, then quiet.
    fn one_turn(
        running: &mut Running<'_>,
        web: u16,
        text: impl Into<JsString>,
        id: &str,
    ) -> Result<Vec<String>, ShadowError> {
        let mut client = Web::open(running, web)?;
        client.rest(running)?;
        client.say(&text.into(), id, running)?;
        client.until(running, "the answer", |f| f.contains("Recorded reply."))?;
        assert!(
            client
                .frames
                .iter()
                .any(|f| f.contains("\"stream_update\"")),
            "no progress note: {:?}",
            client.frames
        );
        client.rest(running)?;
        Ok(client.frames)
    }

    /// The first answer of a run takes three seconds: both sides then always send the progress
    /// note, which is due 1.5 s into a turn, and never a second one.
    fn sink_bench(name: &str) -> Bench {
        let answers = world::answers(|_| Some("Recorded reply.".to_owned()));
        bench(name)
            .with_sink(move || {
                let (mut answer, mut first) = (answers(), true);
                Box::new(move |request| {
                    if request.target.contains("chat") && std::mem::take(&mut first) {
                        std::thread::sleep(std::time::Duration::from_secs(3));
                    }
                    answer(request)
                })
            })
            .unwrap()
    }

    /// A fresh home: each side is given the same files and one message.
    pub fn chat_turn() {
        fresh("chat", Vec::new(), "What does this project hold?", |_| true);
    }

    /// The same on a project with the framework in it.
    pub fn chat_turn_on_a_strada_project() {
        fresh(
            "project",
            world::strada_project(),
            "Which module holds the player?",
            indexed_and_synced,
        );
    }

    /// The three vaults of a project are indexed and the framework's section is in the prompt.
    /// A message sent before that meets a prompt that depends on which of the two was first, in
    /// the original too.
    fn indexed_and_synced(log: &str) -> bool {
        log.contains("Framework knowledge section trimmed")
            && log.matches("async init complete").count() >= 4
    }

    fn fresh(name: &str, files: Vec<(String, Seed)>, text: &str, ready: fn(&str) -> bool) {
        let bench = sink_bench(name);
        let web = world::free_port();
        let mut input = world::input(&bench, web, &[]);
        input.files.extend(files);
        compare(&bench, web, name, &super::expected::all(), |side| {
            let mut frames = Vec::new();
            let effects = bench.drive(&side, &input, |running| {
                running.wait_for("the boot's detached work", |r| ready(&r.stdout()))?;
                frames = one_turn(running, web, text, "m1")?;
                Ok(())
            });
            (effects.unwrap_or_else(|e| panic!("{e}")), frames)
        });
    }

    /// A message whose answer the provider holds back, then `/cancel`, then the late answer.
    pub fn task_cancelled_while_the_provider_thinks() {
        // Whether the held request has arrived, and whether its answer may go out.
        let held = Arc::new((Mutex::new((false, false)), Condvar::new()));
        let gate = Arc::clone(&held);
        let answers = world::answers(|_| Some("Recorded reply.".to_owned()));
        let bench = bench("cancel")
            .with_sink(move || {
                let (mut answer, mut first) = (answers(), true);
                let gate = Arc::clone(&gate);
                Box::new(move |request| {
                    if request.target.contains("chat") && std::mem::take(&mut first) {
                        let (state, turned) = &*gate;
                        let mut now = state.lock().unwrap();
                        now.0 = true;
                        drop(turned.wait_timeout_while(now, HELD, |now| !now.1));
                    }
                    answer(request)
                })
            })
            .unwrap();
        let web = world::free_port();
        let input = world::input(&bench, web, &[]);
        compare(&bench, web, "cancel", &super::expected::all(), |side| {
            *held.0.lock().unwrap() = (false, false);
            let mut frames = Vec::new();
            let effects = bench.drive(&side, &input, |running| {
                let mut client = Web::open(running, web)?;
                client.rest(running)?;
                client.say(&"Describe the project.".into(), "m1", running)?;
                // Not `rest`: the sink answers nothing about its requests while it holds one.
                running.wait_for("the held request", |_| held.0.lock().unwrap().0)?;
                client.say(&"/cancel".into(), "m2", running)?;
                client.until(running, "the cancel's answer", |f| f.contains("ancel"))?;
                held.0.lock().unwrap().1 = true;
                held.1.notify_all();
                client.rest(running)?;
                frames = client.frames;
                Ok(())
            });
            (effects.unwrap_or_else(|e| panic!("{e}")), frames)
        });
    }

    /// The model asks a delegate, whose answer comes back to it. The first call is refused while
    /// the turn is still planning, so it asks again.
    pub fn delegation() {
        const CALL: &str = r#"{"message":{"role":"assistant","content":"","tool_calls":[{"function":{"name":"delegate_analysis","arguments":{"task":"Count the scripts."}}}]},"done":true,"prompt_eval_count":10,"eval_count":3}"#;
        let answers = world::answers(|_| Some("Recorded reply.".to_owned()));
        let bench = bench("delegation")
            .with_sink(move || {
                let (mut answer, mut first) = (answers(), true);
                Box::new(move |request| {
                    // As `sink_bench`: the progress note is then due while the first answer is
                    // still out, on both sides.
                    if request.target.contains("chat") && std::mem::take(&mut first) {
                        std::thread::sleep(Duration::from_secs(3));
                    }
                    let body = String::from_utf8_lossy(&request.body);
                    let asks = body.contains("Survey the project.")
                        && body.contains(r#""name":"delegate_analysis""#)
                        && body.matches(r#""role":"tool""#).count() < 2;
                    if asks {
                        Some(Reply::json(200, CALL))
                    } else {
                        answer(request)
                    }
                })
            })
            .unwrap();
        let web = world::free_port();
        let env = [
            ("MULTI_AGENT_ENABLED", "true"),
            ("TASK_DELEGATION_ENABLED", "true"),
        ];
        let input = world::input(&bench, web, &env);
        compare(
            &bench,
            web,
            "delegation",
            &super::expected::delegation(),
            |side| {
                let mut frames = Vec::new();
                let effects = bench.drive(&side, &input, |running| {
                    let mut client = Web::open(running, web)?;
                    client.rest(running)?;
                    client.say(&"Survey the project.".into(), "m1", running)?;
                    client.until(running, "the answer", |f| f.contains("Recorded reply."))?;
                    client.rest(running)?;
                    frames = without_later_notes(client.frames);
                    Ok(())
                });
                (effects.unwrap_or_else(|e| panic!("{e}")), frames)
            },
        );
    }

    /// The first progress note is due while the first answer is held. Whether another follows
    /// hangs on the clock (one in 4 s at most), so of a delegation, whose turn takes that long
    /// on a busy machine, only the first is compared.
    fn without_later_notes(mut frames: Vec<String>) -> Vec<String> {
        let mut noted = false;
        frames.retain(|f| {
            let note = f.contains("\"stream_update\"") && f.contains("Stage: ");
            !(note && std::mem::replace(&mut noted, true))
        });
        frames
    }

    /// A home the original wrote and left idle: each side gets its own copy of it.
    pub fn chat_turn_on_a_written_home() {
        // Half a pair (a client may send one), a whole one, and a NUL.
        let mut before = JsString::from_units(vec![0xd83d, 0x20, 0xd83d, 0xde80, 0x20, 0]);
        before.push_str("\u{15f}ehir, and what did I ask before?");
        let bench = sink_bench("written");
        let web = world::free_port();
        let input = world::input(&bench, web, &[]);
        bench
            .drive(&world::original(), &input, |running| {
                one_turn(running, web, "What does this project hold?", "m1")?;
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));
        bench.snapshot("written").unwrap();
        compare(
            &bench,
            web,
            "written",
            &super::expected::written(),
            |side| {
                bench.restore("written").unwrap();
                let mut frames = Vec::new();
                let effects = bench.drive_here(&side, &input, None, |running| {
                    frames = one_turn(running, web, before.clone(), "m2")?;
                    Ok(())
                });
                (effects.unwrap_or_else(|e| panic!("{e}")), frames)
            },
        );
    }

    fn compare(
        bench: &Bench,
        web: u16,
        name: &str,
        expected: &[super::expected::Expected],
        mut run: impl FnMut(Side) -> (Effects, Vec<String>),
    ) {
        // W10-CMP3: a recording asks for the original of one script alone.
        if std::env::var_os("SB_CMP3_RECORD").is_some() && super::anchor::recording(name).is_none()
        {
            return;
        }
        let (a, a_frames) = run(world::original());
        let places = || {
            vec![
                (format!("{}/install/src", bench.root()), "<src>"),
                (format!("{}/src", world::repository()), "<src>"),
                (world::repository(), "<repo>"),
                (bench.root(), "<root>"),
                (bench.sink_origin().unwrap(), "<sink>"),
                (
                    bench.sink_origin().unwrap().replace("http://", ""),
                    "<sink-host>",
                ),
                (web.to_string(), "<web>"),
            ]
        };
        let original = super::normal::sections(&a, &a_frames, places());
        if let Some(out) = super::anchor::recording(name) {
            super::anchor::record(&out, name, &original);
            return;
        }
        let (b, b_frames) = run(world::port_side());
        let port = super::normal::sections(&b, &b_frames, places());
        let report = super::normal::report(&original, &port);
        if let Ok(out) = std::env::var("SB_CMP1_REPORT") {
            let out = format!("{out}.{name}");
            std::fs::write(&out, report.join("\n")).unwrap();
            std::fs::write(format!("{out}.original"), super::normal::written(&original)).unwrap();
            std::fs::write(format!("{out}.port"), super::normal::written(&port)).unwrap();
        }
        let mut left = super::normal::against(report, expected);
        // W10-CMP3: both also against what was recorded of the original.
        if super::anchor::recorded(name).is_some() {
            left.extend(super::anchor::against(name, "original", &original, &[]));
            left.extend(super::anchor::against(name, "port", &port, expected));
        }
        assert!(
            left.is_empty(),
            "{name}: {} differences:\n{}",
            left.len(),
            left.join("\n")
        );
    }
}
