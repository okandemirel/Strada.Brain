//! What the parts share: the bench, the two engines and one chat turn.

use sb_js::json::Value;
use sb_replay::shadow::{Bench, Running, ShadowError, Side};

use super::script::Web;
use super::world;

/// This binary is the Rust daemon: the crash points of its statements are armed first.
pub fn daemon(args: &[String]) -> ! {
    sb_sqlite::on_statement(sb_replay::crash::sql_point);
    sb_rt::common::atomic_file::on_rename(|phase, name| {
        sb_replay::crash::point(&format!("{phase} fs rename {name}"));
    });
    let install = std::env::var("STRADA_INSTALL_ROOT").expect("an install root");
    let code = sb_app::index::run(&install, args, Default::default());
    std::process::exit(i32::from(code));
}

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

/// A bench whose sink answers every chat with one reply.
pub fn chat_bench() -> Bench {
    bench()
        .with_sink(world::answers(|_| Some("Recorded reply.".to_owned())))
        .unwrap()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Engine {
    Node,
    Rust,
}

impl Engine {
    pub fn side(self) -> Side {
        match self {
            Engine::Node => world::original(),
            Engine::Rust => world::port_side(),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Engine::Node => "node",
            Engine::Rust => "rust",
        }
    }
}

/// One message and its answer, then quiet.
pub fn one_turn(
    running: &mut Running<'_>,
    web: u16,
    text: &str,
    id: &str,
) -> Result<Vec<String>, ShadowError> {
    let mut client = Web::open(running, web)?;
    client.rest(running)?;
    client.say(&text.into(), id, running)?;
    client.until(running, "the answer", |f| f.contains("Recorded reply."))?;
    client.rest(running)?;
    Ok(client.frames)
}
