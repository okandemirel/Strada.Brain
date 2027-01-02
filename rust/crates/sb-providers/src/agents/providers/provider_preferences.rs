//! `agents/providers/provider-preferences.ts`: each chat's chosen provider and model, in SQLite.

use std::cell::{Cell, RefCell};

use sb_contracts::AppError;
pub use sb_contracts::agents::providers::provider_preferences::ProviderSelectionMode;
use sb_js::json::{Object, Value};
use sb_sqlite::{Connection, Db, DbError, Handle, SqliteProfile};

use super::dynamic_profile_persistence::db_error;
use super::js_value::{is_nullish, to_number, to_text};

#[derive(Clone, Debug, PartialEq)]
pub struct ChatProviderPreference {
    pub chat_id: String,
    pub provider_name: String,
    pub model: Option<String>,
    pub selection_mode: ProviderSelectionMode,
    pub updated_at: f64,
}

const CREATE_TABLE: &str = "
        CREATE TABLE IF NOT EXISTS provider_preferences (
          chat_id TEXT PRIMARY KEY,
          provider_name TEXT NOT NULL,
          model TEXT,
          selection_mode TEXT NOT NULL DEFAULT 'strada-preference-bias',
          updated_at INTEGER NOT NULL
        )
      ";
const CREATE_MARKS: &str = "CREATE TABLE IF NOT EXISTS preference_marks (mark TEXT PRIMARY KEY)";
const ADD_SELECTION_MODE: &str = "ALTER TABLE provider_preferences ADD COLUMN selection_mode TEXT NOT NULL DEFAULT 'strada-preference-bias'";
const GET: &str = "SELECT chat_id, provider_name, model, selection_mode, updated_at FROM provider_preferences WHERE chat_id = ?";
const SET: &str = "INSERT OR REPLACE INTO provider_preferences (chat_id, provider_name, model, selection_mode, updated_at) VALUES (?, ?, ?, ?, ?)";
const DELETE: &str = "DELETE FROM provider_preferences WHERE chat_id = ?";
const GET_MOST_RECENT: &str = "SELECT chat_id, provider_name, model, selection_mode, updated_at FROM provider_preferences WHERE chat_id != ? ORDER BY updated_at DESC LIMIT 1";
const CLAIM: &str = "INSERT OR IGNORE INTO preference_marks VALUES (?)";

fn type_error(message: &str) -> AppError {
    let mut thrown = AppError::new(message);
    thrown.name = "TypeError".to_owned();
    thrown
}

fn prepare_schema(connection: &Connection, name: &str, home: &str) -> Result<(), DbError> {
    sb_sqlite::configure_sqlite_pragmas(connection, name, SqliteProfile::Preferences, home)?;
    sb_sqlite::exec(connection, CREATE_TABLE)?;
    sb_sqlite::exec(connection, CREATE_MARKS)?;
    let columns = sb_sqlite::pragma(connection, "table_info(provider_preferences)")?;
    let has_mode = columns.iter().any(|column| {
        column
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|n| n.to_string_lossy() == "selection_mode")
    });
    if !has_mode {
        sb_sqlite::exec(connection, ADD_SELECTION_MODE)?;
    }
    for statement in [GET, SET, DELETE, GET_MOST_RECENT] {
        sb_sqlite::check(connection, statement)?;
    }
    Ok(())
}

fn preference_of(row: &Object) -> ChatProviderPreference {
    let column = |name| row.get(name).cloned().unwrap_or(Value::Undefined);
    let text = |name| to_text(&column(name)).to_string_lossy();
    let model = column("model");
    ChatProviderPreference {
        chat_id: text("chat_id"),
        provider_name: text("provider_name"),
        model: (!is_nullish(&model)).then(|| text("model")),
        selection_mode: if column("selection_mode") == Value::from("strada-hard-pin") {
            ProviderSelectionMode::StradaHardPin
        } else {
            ProviderSelectionMode::StradaPreferenceBias
        },
        updated_at: to_number(&column("updated_at")),
    }
}

pub struct ProviderPreferenceStore {
    db: Db,
    db_path: String,
    connection: RefCell<Option<Handle>>,
    /// Whether the original's statements exist: they outlive `close`.
    prepared: Cell<bool>,
}

impl ProviderPreferenceStore {
    pub fn new(db: Db, db_path: impl Into<String>) -> Self {
        Self {
            db,
            db_path: db_path.into(),
            connection: RefCell::new(None),
            prepared: Cell::new(false),
        }
    }

    pub fn initialize(&self) -> Result<(), AppError> {
        let dir = sb_js::path::dirname(&self.db_path);
        if !dir.is_empty() && dir != "." && !std::path::Path::new(&dir).exists() {
            sb_sqlite::make_dirs(&dir).map_err(db_error)?;
        }
        let connection = self.db.open(&self.db_path).map_err(db_error)?;
        let name = sb_js::trim(&self.db_path).to_owned();
        let home = sb_sqlite::current_strada_home();
        let prepared = self
            .db
            .with(&connection, move |c| prepare_schema(c, &name, &home));
        if let Err(error) = prepared {
            let _ = self.db.close(&connection);
            return Err(db_error(error));
        }
        *self.connection.borrow_mut() = Some(connection);
        self.prepared.set(true);
        Ok(())
    }

    /// `method` is what the original calls on its statement, which is `undefined` before
    /// `initialize`.
    fn with<R: Send + 'static>(
        &self,
        method: &str,
        run: impl FnOnce(&Connection) -> Result<R, DbError> + Send + 'static,
    ) -> Result<R, AppError> {
        let connection = self.connection.borrow();
        let Some(connection) = connection.as_ref() else {
            return Err(type_error(&if self.prepared.get() {
                "The database connection is not open".to_owned()
            } else {
                format!("Cannot read properties of undefined (reading '{method}')")
            }));
        };
        self.db.with(connection, run).map_err(db_error)
    }

    fn one(&self, sql: &'static str, id: &str) -> Result<Option<ChatProviderPreference>, AppError> {
        let id = [Value::from(id)];
        let row = self.with("get", move |c| sb_sqlite::get(c, sql, &id))?;
        Ok(row.as_ref().map(preference_of))
    }

    pub fn get(&self, chat_id: &str) -> Result<Option<ChatProviderPreference>, AppError> {
        self.one(GET, chat_id)
    }

    /// The most recently updated preference of any chat but `exclude_chat_id`.
    pub fn get_most_recent(
        &self,
        exclude_chat_id: &str,
    ) -> Result<Option<ChatProviderPreference>, AppError> {
        self.one(GET_MOST_RECENT, exclude_chat_id)
    }

    pub fn set(
        &self,
        chat_id: &str,
        provider_name: &str,
        model: Option<&str>,
        selection_mode: ProviderSelectionMode,
    ) -> Result<(), AppError> {
        self.set_values(
            &Value::from(chat_id),
            provider_name,
            &model.map_or(Value::Null, Value::from),
            selection_mode,
        )
    }

    /// [`ProviderPreferenceStore::set`] with the values a request body held, bound as they are.
    pub(crate) fn set_values(
        &self,
        chat_id: &Value,
        provider_name: &str,
        model: &Value,
        selection_mode: ProviderSelectionMode,
    ) -> Result<(), AppError> {
        let row = [
            chat_id.clone(),
            Value::from(provider_name),
            match model {
                Value::Undefined => Value::Null,
                model => model.clone(),
            },
            Value::from(selection_mode.as_str()),
            Value::Number(sb_rt::date_now()),
        ];
        self.with("run", move |c| sb_sqlite::run(c, SET, &row))?;
        Ok(())
    }

    pub fn delete(&self, chat_id: &str) -> Result<(), AppError> {
        let id = [Value::from(chat_id)];
        self.with("run", move |c| sb_sqlite::run(c, DELETE, &id))?;
        Ok(())
    }

    /// True the first time `mark` is asked for on this database, false ever after.
    pub fn claim_once(&self, mark: &str) -> Result<bool, AppError> {
        if self.connection.borrow().is_none() {
            return Err(type_error(
                "Cannot read properties of null (reading 'prepare')",
            ));
        }
        let mark = [Value::from(mark)];
        Ok(self.with("run", move |c| sb_sqlite::run(c, CLAIM, &mark))? > 0)
    }

    pub fn close(&self) {
        if let Some(connection) = self.connection.borrow_mut().take() {
            let _ = self.db.close(&connection);
        }
    }
}
