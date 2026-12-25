//! `agents/providers/selection/model-facts.ts`: what is known about a model, and who wins when two
//! sources disagree. An unknown price is unknown, never 0.

use hashlink::LinkedHashMap;
use sb_js::json::{self, Object, Value};
use sb_js::number::to_number;
use sb_js::{DepthGuard, template_string};
use sb_log::{Meta, get_logger_safe};
use sb_sqlite::{Connection, Db, DbError, Handle};
use sb_values::common::cost_model::is_free_model_id;

/// Providers that run on the operator's own machine: a call on them costs nothing.
pub const LOCAL_PROVIDERS: [&str; 4] = ["ollama", "llamacpp", "lmstudio", "vllm"];

/// A price as a feed or a cache states it, read as evidence: free by rule is 0 whatever the
/// source says, otherwise a missing price and a 0 are both unknown.
pub fn evidenced_price(value: Option<f64>, provider: &str, model: &str) -> Option<f64> {
    if is_free_model_id(model) || LOCAL_PROVIDERS.contains(&sb_js::to_lower_case(provider).as_str())
    {
        return Some(0.0);
    }
    value.filter(|price| *price != 0.0)
}

/// What one feed states about one model. An absent field is unknown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelFacts {
    pub context_window: Option<f64>,
    pub max_output_tokens: Option<f64>,
    pub input_price_per_million: Option<f64>,
    pub output_price_per_million: Option<f64>,
    pub supports_vision: Option<bool>,
    pub supports_tool_calling: Option<bool>,
    pub supports_thinking: Option<bool>,
    /// The `reasoning_effort` values the model accepts; empty means it takes none. A list, as
    /// the feeds give it; what a database holds is not checked.
    pub reasoning_efforts: Option<Value>,
    pub release_date: Option<String>,
    pub status: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FeedSource {
    ModelsDev,
    Litellm,
}

impl FeedSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ModelsDev => "models.dev",
            Self::Litellm => "litellm",
        }
    }
}

/// The order in which sources are believed, field by field.
const SOURCE_ORDER: [FeedSource; 2] = [FeedSource::ModelsDev, FeedSource::Litellm];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelFactRow {
    /// The feed's provider under Strada's spelling ("anthropic" is "claude").
    pub feed_provider: String,
    pub model: String,
    pub facts: ModelFacts,
}

/// The id a feed knows a configured model id by: the "opencode/" namespace is Strada's.
pub fn feed_model_id<'a>(feed_provider: &str, model: &'a str) -> &'a str {
    if feed_provider.starts_with("opencode") {
        model.strip_prefix("opencode/").unwrap_or(model)
    } else {
        model
    }
}

/// `first`'s stated fields, then `second`'s.
fn fill_gaps(first: &ModelFacts, second: &ModelFacts) -> ModelFacts {
    ModelFacts {
        context_window: first.context_window.or(second.context_window),
        max_output_tokens: first.max_output_tokens.or(second.max_output_tokens),
        input_price_per_million: first
            .input_price_per_million
            .or(second.input_price_per_million),
        output_price_per_million: first
            .output_price_per_million
            .or(second.output_price_per_million),
        supports_vision: first.supports_vision.or(second.supports_vision),
        supports_tool_calling: first.supports_tool_calling.or(second.supports_tool_calling),
        supports_thinking: first.supports_thinking.or(second.supports_thinking),
        reasoning_efforts: first
            .reasoning_efforts
            .clone()
            .or_else(|| second.reasoning_efforts.clone()),
        release_date: first
            .release_date
            .clone()
            .or_else(|| second.release_date.clone()),
        status: first.status.clone().or_else(|| second.status.clone()),
    }
}

/// The bytes of a column that holds a blob, which reads as a `Buffer`.
fn blob(value: &Value) -> Option<Vec<u8>> {
    let bytes = value.get("data")?.as_array()?.iter();
    bytes.map(|b| b.as_number().map(|b| b as u8)).collect()
}

/// `${value}` of a column.
fn text_of(value: Option<&Value>) -> String {
    if let Some(bytes) = value.and_then(blob) {
        return String::from_utf8_lossy(&bytes).into_owned();
    }
    value.map_or_else(
        || "undefined".to_owned(),
        |value| template_string(value, &mut DepthGuard::new(64)).unwrap_or_default(),
    )
}

/// A stored row as facts. An `Err` is `String(error)` of what `JSON.parse` threw.
fn facts_of(row: &Object) -> Result<ModelFacts, String> {
    let column = |name: &str| row.get(name).filter(|v| !matches!(v, Value::Null));
    // A numeric column can hold text or a blob, which the original does not check: it counts as
    // what `Number` makes of it wherever it is compared.
    let number = |name: &str| {
        column(name).map(|v| match v {
            Value::Number(n) => *n,
            other => to_number(&text_of(Some(other))),
        })
    };
    let flag = |name: &str| column(name).map(|v| v.as_number() == Some(1.0));
    let text = |name: &str| {
        column(name).map(|v| match v {
            Value::String(s) => s.to_string_lossy(),
            other => text_of(Some(other)),
        })
    };
    let reasoning_efforts = match column("reasoning_efforts") {
        None => None,
        Some(stored) => {
            let parsed = match stored {
                Value::String(s) => json::parse_js(s),
                other => json::parse(&text_of(Some(other))),
            };
            Some(parsed.map_err(|e| format!("{:?}: {}", e.kind, e.message))?)
        }
    };
    Ok(ModelFacts {
        context_window: number("context_window"),
        max_output_tokens: number("max_output_tokens"),
        input_price_per_million: number("input_price_per_million"),
        output_price_per_million: number("output_price_per_million"),
        supports_vision: flag("supports_vision"),
        supports_tool_calling: flag("supports_tool_calling"),
        supports_thinking: flag("supports_thinking"),
        reasoning_efforts,
        release_date: text("release_date"),
        status: text("status"),
    })
}

type Rows = LinkedHashMap<String, ModelFacts>;

const CREATE_TABLE: &str = "
      CREATE TABLE IF NOT EXISTS model_facts (
        source TEXT NOT NULL,
        feed_provider TEXT NOT NULL,
        model TEXT NOT NULL,
        context_window INTEGER,
        max_output_tokens INTEGER,
        input_price_per_million REAL,
        output_price_per_million REAL,
        supports_vision INTEGER,
        supports_tool_calling INTEGER,
        supports_thinking INTEGER,
        reasoning_efforts TEXT,
        release_date TEXT,
        status TEXT,
        PRIMARY KEY (source, feed_provider, model)
      )
    ";

const INSERT: &str = "INSERT INTO model_facts VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";

fn key(feed_provider: &str, model: &str) -> String {
    format!("{feed_provider}\u{0}{model}")
}

fn opt_number(value: Option<f64>) -> Value {
    value.map_or(Value::Null, Value::Number)
}

fn flag_column(value: Option<bool>) -> Value {
    value.map_or(Value::Null, |v| Value::Number(if v { 1.0 } else { 0.0 }))
}

fn opt_text(value: Option<&String>) -> Value {
    value.map_or(Value::Null, |v| Value::from(v.as_str()))
}

fn parameters(source: FeedSource, slot: &str, f: &ModelFacts) -> Result<Vec<Value>, DbError> {
    let mut parts = slot.split('\u{0}');
    let part = |part: Option<&str>| part.map_or(Value::Undefined, Value::from);
    let feed_provider = part(parts.next());
    let model = part(parts.next());
    let efforts = match &f.reasoning_efforts {
        None => Value::Null,
        Some(efforts) => Value::from(
            json::stringify(efforts)
                .map_err(|e| DbError::Error(e.message))?
                .as_str(),
        ),
    };
    Ok(vec![
        Value::from(source.as_str()),
        feed_provider,
        model,
        opt_number(f.context_window),
        opt_number(f.max_output_tokens),
        opt_number(f.input_price_per_million),
        opt_number(f.output_price_per_million),
        flag_column(f.supports_vision),
        flag_column(f.supports_tool_calling),
        flag_column(f.supports_thinking),
        efforts,
        opt_text(f.release_date.as_ref()),
        opt_text(f.status.as_ref()),
    ])
}

/// `insert = db.prepare(...)`, then the delete and the inserts in one `db.transaction`.
fn write(connection: &Connection, source: FeedSource, rows: &Rows) -> Result<(), DbError> {
    sb_sqlite::check(connection, INSERT)?;
    // Inside a transaction of the caller's, a savepoint of its own.
    let nested = !connection.is_autocommit();
    let (before, after, undo) = if nested {
        (
            "SAVEPOINT `\t_bs3.\t`",
            "RELEASE `\t_bs3.\t`",
            "ROLLBACK TO `\t_bs3.\t`",
        )
    } else {
        ("BEGIN", "COMMIT", "ROLLBACK")
    };
    sb_sqlite::exec(connection, before)?;
    let done = (|| {
        sb_sqlite::run(
            connection,
            "DELETE FROM model_facts WHERE source = ?",
            &[Value::from(source.as_str())],
        )?;
        for (slot, facts) in rows {
            sb_sqlite::run(connection, INSERT, &parameters(source, slot, facts)?)?;
        }
        sb_sqlite::exec(connection, after)
    })();
    if done.is_err() && !connection.is_autocommit() {
        sb_sqlite::exec(connection, undo)?;
        if nested {
            sb_sqlite::exec(connection, after)?;
        }
    }
    done
}

/// The `model_facts` table: one row per (source, feed provider, model), held in memory for
/// lookups. Without a database it is memory only. A source is replaced whole, and only by a
/// fetch that returned rows.
#[derive(Default)]
pub struct ModelFactsStore {
    db: Option<(Db, Handle)>,
    /// Keyed by the `source` column, which a database can hold anything in.
    by_source: LinkedHashMap<String, Rows>,
}

impl ModelFactsStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn attach(&mut self, db: Db, connection: Handle) -> Result<(), DbError> {
        self.db = Some((db.clone(), connection.clone()));
        let rows = db.with(&connection, |c| {
            sb_sqlite::exec(c, CREATE_TABLE)?;
            sb_sqlite::all(c, "SELECT * FROM model_facts", &[])
        })?;
        for row in rows {
            match facts_of(&row) {
                Ok(facts) => {
                    let slot = key(
                        &text_of(row.get("feed_provider")),
                        &text_of(row.get("model")),
                    );
                    // A blob is an object to the original's `Map`, which no source finds again.
                    let source = match row.get("source") {
                        Some(source) if blob(source).is_some() => "\u{0}Buffer".to_owned(),
                        source => text_of(source),
                    };
                    self.rows_of(&source).replace(slot, facts);
                }
                Err(error) => {
                    let mut meta = Meta::new();
                    meta.insert("model", row.get("model").cloned().unwrap_or_default());
                    meta.insert("error", error.as_str());
                    // A log call never fails its caller.
                    let _ =
                        get_logger_safe().warn("ModelFacts: skipping a corrupt row", Some(meta));
                }
            }
        }
        Ok(())
    }

    pub fn detach(&mut self) {
        self.db = None;
    }

    pub fn is_empty(&self) -> bool {
        self.by_source.values().all(Rows::is_empty)
    }

    pub fn replace(&mut self, source: FeedSource, rows: &[ModelFactRow]) {
        if rows.is_empty() {
            return;
        }
        let mut next = Rows::new();
        for row in rows {
            let slot = key(&row.feed_provider, &row.model);
            // A feed can list one model twice under one provider: the first row wins, the rest
            // fill its gaps.
            match next.get_mut(&slot) {
                Some(held) => *held = fill_gaps(held, &row.facts),
                None => {
                    next.insert(slot, row.facts.clone());
                }
            }
        }
        self.persist(source, &next);
        self.by_source.replace(source.as_str().to_owned(), next);
    }

    /// What the feeds state about `model` under `feed_provider`; `None` when neither lists it.
    pub fn get(&self, feed_provider: &str, model: &str) -> Option<ModelFacts> {
        let slot = key(feed_provider, feed_model_id(feed_provider, model));
        let mut merged: Option<ModelFacts> = None;
        for source in SOURCE_ORDER {
            let held = self
                .by_source
                .get(source.as_str())
                .and_then(|rows| rows.get(&slot));
            if let Some(facts) = held {
                merged = Some(match &merged {
                    Some(merged) => fill_gaps(merged, facts),
                    None => facts.clone(),
                });
            }
        }
        merged
    }

    fn rows_of(&mut self, source: &str) -> &mut Rows {
        self.by_source
            .entry(source.to_owned())
            .or_insert_with(Rows::new)
    }

    fn persist(&self, source: FeedSource, rows: &Rows) {
        let Some((db, connection)) = &self.db else {
            return;
        };
        let rows = rows.clone();
        if let Err(error) = db.with(connection, move |c| write(c, source, &rows)) {
            let mut meta = Meta::new();
            meta.insert("error", error.message());
            let _ = get_logger_safe().warn("ModelFacts save failed", Some(meta));
        }
    }
}
