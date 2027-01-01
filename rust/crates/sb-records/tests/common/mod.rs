// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, dead_code)]

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::task::{Context, Poll, Waker};

use sb_js::json::Value;

/// Polls once. The original's methods have no `await`, so neither have the port's.
pub fn ready<T>(future: impl Future<Output = T>) -> T {
    match pin!(future)
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("an await the original does not have"),
    }
}

/// A folder of its own, removed with it.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sb-records-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(sb_log::node_fs::canonicalize(dir).unwrap())
    }

    pub fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }

    pub fn join(&self, relative: &str) -> String {
        format!("{}/{relative}", self.path())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-records")
        .join(name)
}

/// The dump of a database file, as `node/schema.mjs` gives it.
pub fn dump(file: &str) -> Value {
    let connection = sb_sqlite::open_database(file).unwrap();
    sb_replay::schema::dump(|sql| {
        sb_sqlite::all(&connection, sql, &[])
            .map(|rows| rows.into_iter().map(Value::Object).collect())
    })
    .unwrap()
}
