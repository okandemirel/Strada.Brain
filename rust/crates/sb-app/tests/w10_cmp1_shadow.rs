//! W10-CMP1: both daemons on the same inputs. The original runs `src/index.ts`, the port this
//! test binary, which then is the daemon. Needs `node` and the repository's `node_modules`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

#[cfg(unix)]
#[path = "w10_cmp1/expected.rs"]
mod expected;
#[cfg(unix)]
#[path = "w10_cmp1/normal.rs"]
mod normal;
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
    run::chat_turn();
    run::chat_turn_on_a_written_home();
}

#[cfg(not(unix))]
fn main() {}

#[cfg(unix)]
mod run {
    use sb_js::json::Value;
    use sb_replay::shadow::{Bench, Effects, Side};

    use sb_replay::shadow::{Running, ShadowError};

    use super::script::Web;
    use super::world;

    pub fn bench() -> Bench {
        Bench::new().unwrap().with_databases(Box::new(|file| {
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
        text: &str,
        id: &str,
    ) -> Result<Vec<String>, ShadowError> {
        let mut client = Web::open(running, web)?;
        client.rest(running)?;
        client.say(text, id, running)?;
        client.until(running, "the answer", |f| f.contains("Recorded reply."))?;
        client.rest(running)?;
        Ok(client.frames)
    }

    fn sink_bench() -> Bench {
        bench()
            .with_sink(world::answers(|_| Some("Recorded reply.".to_owned())))
            .unwrap()
    }

    /// A fresh home: each side is given the same files and one message.
    pub fn chat_turn() {
        let bench = sink_bench();
        let web = world::free_port();
        let input = world::input(&bench, web, &[]);
        compare(&bench, web, "chat", &super::expected::all(), |side| {
            let mut frames = Vec::new();
            let effects = bench.drive(&side, &input, |running| {
                frames = one_turn(running, web, "What does this project hold?", "m1")?;
                Ok(())
            });
            (effects.unwrap_or_else(|e| panic!("{e}")), frames)
        });
    }

    /// A home the original wrote and left idle: each side gets its own copy of it.
    pub fn chat_turn_on_a_written_home() {
        let bench = sink_bench();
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
                    frames = one_turn(running, web, "And what did I ask before?", "m2")?;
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
        let (a, a_frames) = run(world::original());
        let (b, b_frames) = run(world::port_side());
        let places = || {
            vec![
                (format!("{}/install/src", bench.root()), "<src>"),
                (format!("{}/src", world::repository()), "<src>"),
                (world::repository(), "<repo>"),
                (bench.root(), "<root>"),
                (bench.sink_origin().unwrap(), "<sink>"),
                (web.to_string(), "<web>"),
            ]
        };
        let original = super::normal::sections(&a, &a_frames, places());
        let port = super::normal::sections(&b, &b_frames, places());
        let report = super::normal::report(&original, &port);
        if let Ok(out) = std::env::var("SB_CMP1_REPORT") {
            let out = format!("{out}.{name}");
            std::fs::write(&out, report.join("\n")).unwrap();
            std::fs::write(format!("{out}.original"), super::normal::written(&original)).unwrap();
            std::fs::write(format!("{out}.port"), super::normal::written(&port)).unwrap();
        }
        let left = super::normal::against(report, expected);
        assert!(
            left.is_empty(),
            "{name}: {} differences:\n{}",
            left.len(),
            left.join("\n")
        );
    }
}
