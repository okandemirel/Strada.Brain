// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, dead_code)]

use std::path::{Path, PathBuf};

use sb_js::json::Value;
use sb_replay::shadow::{Bench, Side};
use sb_replay::sink::{Exchange, Reply};

pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-replay")
        .join(name)
}

/// A program of the fixtures, run as the original is.
pub fn stand_in(name: &str) -> Side {
    Side::original(&format!("rust/fixtures/sb-replay/{name}"))
}

/// A bench that reads its databases with the app's SQLite.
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

pub fn exchange(method: &str, path: &str, reply: Reply) -> Exchange {
    Exchange {
        method: method.to_owned(),
        path: path.to_owned(),
        reply,
    }
}
