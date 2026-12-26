//! The three tables of the model cache the service owns (`model_facts` is the facts store's).

use sb_contracts::AppError;
use sb_js::json::{self, Object, Value};
use sb_log::logger::error_value;
use sb_log::{Meta, get_logger};
use sb_sqlite::{Connection, Db, DbError, Handle, SqliteProfile};

use super::snapshots::{Snapshots, snapshot_value};
use super::{ModelInfo, Models};
use crate::agents::providers::dynamic_profile_persistence::db_error;
use crate::agents::providers::js_value::{is_nullish, to_number, to_text};
use crate::agents::providers::selection::model_facts::evidenced_price;
use crate::agents::providers::selection::model_feeds::feed_provider_key;

const CREATE_TABLES: [&str; 3] = [
    "
      CREATE TABLE IF NOT EXISTS model_info (
        id TEXT PRIMARY KEY,
        provider TEXT NOT NULL,
        context_window INTEGER NOT NULL,
        max_output_tokens INTEGER NOT NULL,
        input_price_per_million REAL NOT NULL,
        output_price_per_million REAL NOT NULL,
        supports_vision INTEGER NOT NULL DEFAULT 0,
        supports_thinking INTEGER NOT NULL DEFAULT 0,
        supports_tool_calling INTEGER NOT NULL DEFAULT 0,
        supports_streaming INTEGER NOT NULL DEFAULT 0,
        last_updated INTEGER NOT NULL
      )
    ",
    "
      CREATE TABLE IF NOT EXISTS model_meta (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
      )
    ",
    "
      CREATE TABLE IF NOT EXISTS provider_official_snapshot (
        provider TEXT PRIMARY KEY,
        last_updated INTEGER NOT NULL,
        source_urls_json TEXT NOT NULL,
        signals_json TEXT NOT NULL,
        feature_tags_json TEXT NOT NULL
      )
    ",
];

const UPSERT_MODEL: &str = "
      INSERT OR REPLACE INTO model_info
        (id, provider, context_window, max_output_tokens,
         input_price_per_million, output_price_per_million,
         supports_vision, supports_thinking, supports_tool_calling, supports_streaming,
         last_updated)
      VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
    ";
const SELECT_MODELS: &str = "SELECT * FROM model_info";
const CLEAR_MODELS: &str = "DELETE FROM model_info";
const UPSERT_SNAPSHOT: &str = "
      INSERT OR REPLACE INTO provider_official_snapshot
        (provider, last_updated, source_urls_json, signals_json, feature_tags_json)
      VALUES (?, ?, ?, ?, ?)
    ";
const SELECT_SNAPSHOTS: &str = "SELECT * FROM provider_official_snapshot";
const CLEAR_SNAPSHOTS: &str = "DELETE FROM provider_official_snapshot";
const SET_META: &str = "INSERT OR REPLACE INTO model_meta (key, value) VALUES (?, ?)";
const GET_META: &str = "SELECT value FROM model_meta WHERE key = ?";

#[derive(Clone)]
pub(super) struct Repository {
    db: Db,
    connection: Handle,
}

/// `mkdirSync`, `new Database`, the pragmas, the tables and the statements.
pub(super) fn open(db: Db, db_path: &str) -> Result<Repository, AppError> {
    let dir = sb_js::path::dirname(db_path);
    if !dir.is_empty() && dir != "." && !std::path::Path::new(&dir).exists() {
        sb_sqlite::make_dirs(&dir).map_err(db_error)?;
    }
    let connection = db.open(db_path).map_err(db_error)?;
    Ok(Repository { db, connection })
}

/// One `db.transaction`: the clear, then the inserts.
fn replace_table(
    connection: &Connection,
    clear: &str,
    insert: &str,
    rows: &[Vec<Value>],
) -> Result<(), DbError> {
    sb_sqlite::exec(connection, "BEGIN")?;
    let done = (|| {
        sb_sqlite::run(connection, clear, &[])?;
        for row in rows {
            sb_sqlite::run(connection, insert, row)?;
        }
        sb_sqlite::exec(connection, "COMMIT")
    })();
    if done.is_err() && !connection.is_autocommit() {
        sb_sqlite::exec(connection, "ROLLBACK")?;
    }
    done
}

fn flag(held: bool) -> Value {
    Value::Number(if held { 1.0 } else { 0.0 })
}

fn model_parameters(model: &ModelInfo) -> Vec<Value> {
    vec![
        Value::from(model.id.as_str()),
        Value::from(model.provider.as_str()),
        Value::Number(model.context_window),
        Value::Number(model.max_output_tokens),
        Value::Number(model.input_price_per_million.unwrap_or(0.0)),
        Value::Number(model.output_price_per_million.unwrap_or(0.0)),
        flag(model.supports_vision),
        flag(model.supports_thinking),
        flag(model.supports_tool_calling),
        flag(model.supports_streaming),
        Value::Number(model.last_updated),
    ]
}

fn warn_failed(message: &str, error: &str) {
    if let Ok(logger) = get_logger() {
        let mut meta = Meta::new();
        meta.insert("error", error);
        let _ = logger.warn(message, Some(meta));
    }
}

/// A row of `model_info`. `None` where the original throws: a provider that is no string.
fn model_of(row: &Object) -> Option<(String, ModelInfo)> {
    let column = |name| row.get(name).cloned().unwrap_or(Value::Undefined);
    let text = |name| to_text(&column(name)).to_string_lossy();
    let number = |name| to_number(&column(name));
    let id = text("id");
    // `provider.toLowerCase` or `raw.trim` is not a function.
    let provider = column("provider").as_str()?.to_string_lossy();
    let price = |name| {
        let stated = Some(column(name)).filter(|v| !is_nullish(v));
        evidenced_price(stated.map(|v| to_number(&v)), &provider, &id)
    };
    let held = |name| column(name) == Value::Number(1.0);
    let model = ModelInfo {
        input_price_per_million: price("input_price_per_million"),
        output_price_per_million: price("output_price_per_million"),
        provider: feed_provider_key(&provider).ok()?,
        context_window: number("context_window"),
        max_output_tokens: number("max_output_tokens"),
        supports_vision: held("supports_vision"),
        supports_thinking: held("supports_thinking"),
        supports_tool_calling: held("supports_tool_calling"),
        supports_streaming: held("supports_streaming"),
        last_updated: number("last_updated"),
        id: id.clone(),
    };
    Some((id, model))
}

impl Repository {
    /// The pragmas, the tables, then every statement prepared, in the original's order.
    pub(super) fn prepare(&self, db_path: &str) -> Result<(), AppError> {
        let name = sb_js::trim(db_path).to_owned();
        let home = sb_sqlite::current_strada_home();
        self.db
            .with(&self.connection, move |c| {
                sb_sqlite::configure_sqlite_pragmas(c, &name, SqliteProfile::Preferences, &home)?;
                for table in CREATE_TABLES {
                    sb_sqlite::exec(c, table)?;
                }
                for statement in [
                    UPSERT_MODEL,
                    SELECT_MODELS,
                    CLEAR_MODELS,
                    UPSERT_SNAPSHOT,
                    SELECT_SNAPSHOTS,
                    CLEAR_SNAPSHOTS,
                    SET_META,
                    GET_META,
                ] {
                    sb_sqlite::check(c, statement)?;
                }
                Ok(())
            })
            .map_err(db_error)
    }

    pub(super) fn connection(&self) -> (Db, Handle) {
        (self.db.clone(), self.connection.clone())
    }

    pub(super) fn close(&self) {
        let _ = self.db.close(&self.connection);
    }

    fn all(&self, sql: &'static str) -> Result<Vec<Object>, DbError> {
        self.db
            .with(&self.connection, move |c| sb_sqlite::all(c, sql, &[]))
    }

    /// Reads the cached models into `models`; `false` when a row or the read failed, which
    /// keeps what was read before it.
    pub(super) fn load_models(&self, models: &mut Models) -> bool {
        let Ok(rows) = self.all(SELECT_MODELS) else {
            return false;
        };
        for row in &rows {
            let Some((id, model)) = model_of(row) else {
                return false;
            };
            models.replace(id, model);
        }
        true
    }

    pub(super) fn load_snapshots(&self, snapshots: &mut Snapshots) {
        let Ok(rows) = self.all(SELECT_SNAPSHOTS) else {
            return;
        };
        for row in rows {
            let column = |name| row.get(name).cloned().unwrap_or(Value::Undefined);
            let parsed = |name| json::parse_js(&to_text(&column(name)));
            let provider = column("provider");
            let columns = parsed("source_urls_json")
                .and_then(|urls| Ok((urls, parsed("signals_json")?, parsed("feature_tags_json")?)));
            match columns {
                Ok((urls, signals, tags)) => {
                    let key = to_text(&provider).to_string_lossy();
                    let snapshot =
                        snapshot_value(provider, column("last_updated"), urls, signals, tags);
                    snapshots.replace(key, snapshot);
                }
                Err(error) => {
                    if let Ok(logger) = get_logger() {
                        let mut meta = Meta::new();
                        meta.insert("provider", provider);
                        meta.insert(
                            "err",
                            error_value("SyntaxError", error.message.as_str(), None, None, None),
                        );
                        let _ = logger.warn(
                            "ModelIntelligence: skipping corrupt provider snapshot row",
                            Some(meta),
                        );
                    }
                }
            }
        }
    }

    pub(super) fn save_models(&self, models: &Models) {
        let rows: Vec<_> = models.values().map(model_parameters).collect();
        let saved = self.db.with(&self.connection, move |c| {
            replace_table(c, CLEAR_MODELS, UPSERT_MODEL, &rows)
        });
        if let Err(error) = saved {
            warn_failed("ModelIntelligence DB save failed", error.message());
        }
    }

    pub(super) fn save_snapshots(&self, snapshots: &Snapshots) {
        let rows: Result<Vec<Vec<Value>>, String> = snapshots
            .values()
            .map(|snapshot| {
                let column = |name| snapshot.get(name).cloned().unwrap_or(Value::Undefined);
                let text = |name| {
                    json::stringify(&column(name))
                        .map(Value::from)
                        .map_err(|e| e.message)
                };
                Ok(vec![
                    column("provider"),
                    column("lastUpdated"),
                    text("sourceUrls")?,
                    text("signals")?,
                    text("featureTags")?,
                ])
            })
            .collect();
        let saved = rows.and_then(|rows| {
            self.db
                .with(&self.connection, move |c| {
                    replace_table(c, CLEAR_SNAPSHOTS, UPSERT_SNAPSHOT, &rows)
                })
                .map_err(|e| e.message().to_owned())
        });
        if let Err(error) = saved {
            warn_failed("Provider official snapshot save failed", &error);
        }
    }

    /// `Number(row.value)` of `last_refresh`; 0 without a row or when the read fails.
    pub(super) fn last_refresh(&self) -> f64 {
        let row = self.db.with(&self.connection, |c| {
            sb_sqlite::get(c, GET_META, &[Value::from("last_refresh")])
        });
        match row {
            Ok(Some(row)) => row.get("value").map_or(f64::NAN, to_number),
            _ => 0.0,
        }
    }

    pub(super) fn set_last_refresh(&self, timestamp: f64) {
        let parameters = [
            Value::from("last_refresh"),
            Value::from(sb_js::number::number_to_string(timestamp)),
        ];
        // Not critical.
        let _ = self.db.with(&self.connection, move |c| {
            sb_sqlite::run(c, SET_META, &parameters)
        });
    }
}
