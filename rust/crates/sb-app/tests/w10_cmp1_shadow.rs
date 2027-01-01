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
}

#[cfg(not(unix))]
fn main() {}

#[cfg(unix)]
mod run {
    use sb_js::json::Value;
    use sb_replay::shadow::{Bench, Effects};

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

    pub fn chat_turn() {
        let bench = bench()
            .with_sink(world::answers(|_| Some("Recorded reply.".to_owned())))
            .unwrap();
        let web = world::free_port();
        let input = world::input(&bench, web, &[]);
        let run = |side| -> (Effects, Vec<String>) {
            let mut frames = Vec::new();
            let effects = bench
                .drive(&side, &input, |running| {
                    let mut client = Web::open(running, web)?;
                    client.rest(running)?;
                    client.say("What does this project hold?", "m1", running)?;
                    client.until(running, "the answer", |f| f.contains("Recorded reply."))?;
                    client.rest(running)?;
                    frames = client.frames.clone();
                    Ok(())
                })
                .unwrap_or_else(|e| panic!("{e}"));
            (effects, frames)
        };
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
            std::fs::write(&out, report.join("\n")).unwrap();
            std::fs::write(format!("{out}.original"), super::normal::written(&original)).unwrap();
            std::fs::write(format!("{out}.port"), super::normal::written(&port)).unwrap();
        }
        let left = super::normal::against(report, &super::expected::all());
        assert!(
            left.is_empty(),
            "{} differences:\n{}",
            left.len(),
            left.join("\n")
        );
    }
}
