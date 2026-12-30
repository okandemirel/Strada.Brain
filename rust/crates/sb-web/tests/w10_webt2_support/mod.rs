//! What the W10-WEBT2 tests share: a real canvas store with its database at hand, so that a
//! test can put it into the state the original mocks.

#![allow(dead_code, clippy::unwrap_used, clippy::disallowed_methods)]

pub mod held_out;

use std::rc::Rc;

use sb_sqlite::{Db, Handle};
use sb_web::dashboard::canvas_storage::{CanvasSave, CanvasState, CanvasStorage};
use serde_json::Value;

/// A store, and the connection it runs on.
pub struct Store {
    pub storage: Rc<CanvasStorage>,
    pub db: Db,
    pub handle: Handle,
}

impl Store {
    /// `new CanvasStorage(new Database(":memory:"))`.
    pub fn memory() -> Self {
        Self::at(&Db::spawn().unwrap(), ":memory:")
    }

    /// A store over another connection to `path`.
    pub fn at(db: &Db, path: &str) -> Self {
        let handle = db.open(path).unwrap();
        let storage = CanvasStorage::new(db.clone(), handle.clone()).unwrap();
        Store {
            storage: Rc::new(storage),
            db: db.clone(),
            handle,
        }
    }

    /// `db.exec(sql)`.
    pub fn exec(&self, sql: &'static str) {
        self.db
            .with(&self.handle, move |c| sb_sqlite::exec(c, sql))
            .unwrap();
    }

    /// The rows of a query, as objects.
    pub fn rows(&self, sql: &'static str) -> Vec<sb_js::json::Object> {
        self.db
            .with(&self.handle, move |c| sb_sqlite::all(c, sql, &[]))
            .unwrap()
    }

    pub fn row_count(&self) -> f64 {
        let rows = self.rows("SELECT COUNT(*) AS n FROM canvas_states");
        rows[0]
            .get("n")
            .and_then(sb_js::json::Value::as_number)
            .unwrap()
    }

    pub fn save(&self, state: CanvasSave) {
        self.storage.save(state).unwrap();
    }

    pub fn row(&self, session: &str) -> Option<CanvasState> {
        self.storage.get_by_session(session).unwrap()
    }
}

/// A `CanvasState` with what the original leaves `undefined` left out.
pub fn state(id: &str, session: &str) -> CanvasSave {
    CanvasSave {
        id: id.into(),
        session_id: session.to_owned(),
        user_id: None,
        project_fingerprint: None,
        shapes: "[]".to_owned(),
        connections: "[]".to_owned(),
        viewport: None,
        version: None,
        created_at: sb_js::json::Value::Number(sb_rt::date_now()),
        updated_at: sb_rt::date_now(),
    }
}

/// The text of a column.
pub fn text(value: &sb_js::json::Value) -> String {
    value.as_str().unwrap().to_string_lossy()
}

pub fn number(value: &sb_js::json::Value) -> f64 {
    value.as_number().unwrap()
}

/// `JSON.parse` of a column.
pub fn parsed(value: &sb_js::json::Value) -> Value {
    serde_json::from_str(&text(value)).unwrap()
}
