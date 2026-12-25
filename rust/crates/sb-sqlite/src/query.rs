//! Statements as better-sqlite3 runs them. A parameter is bound as JavaScript hands it over (a
//! number is always a double, a lone surrogate becomes U+FFFD), an array is spread and a plain
//! object holds named parameters; a row is an object of its columns. A statement with named
//! parameters is run by [`run_named`].

use rusqlite::types::{ToSqlOutput, ValueRef};
use rusqlite::{Connection, Rows, Statement};
use sb_js::json::{Object, Value};

use crate::DbError;
use crate::observe::around;

const UNBINDABLE: &str = "SQLite3 can only bind numbers, strings, bigints, buffers, and null";
const TOO_MANY: &str = "Too many parameter values were provided";
const TOO_FEW: &str = "Too few parameter values were provided";

fn bind_one(statement: &mut Statement<'_>, index: usize, value: &Value) -> Result<(), DbError> {
    let text;
    let bound = match value {
        Value::Undefined | Value::Null => ValueRef::Null,
        Value::Number(n) => ValueRef::Real(*n),
        Value::String(s) => {
            text = s.to_string_lossy();
            ValueRef::Text(text.as_bytes())
        }
        Value::Bool(_) | Value::Array(_) | Value::Object(_) => {
            return Err(DbError::Type(UNBINDABLE.to_owned()));
        }
    };
    if index > statement.parameter_count() {
        return Err(DbError::Range(TOO_MANY.to_owned()));
    }
    Ok(statement.raw_bind_parameter(index, ToSqlOutput::Borrowed(bound))?)
}

fn bind(statement: &mut Statement<'_>, params: &[Value]) -> Result<(), DbError> {
    statement.clear_bindings();
    let mut count = 0;
    let mut named = false;
    for param in params {
        match param {
            Value::Array(items) => {
                for item in items {
                    count += 1;
                    bind_one(statement, count, item)?;
                }
            }
            // The statement has no named parameter for it to fill.
            Value::Object(_) if !named => named = true,
            Value::Object(_) => {
                return Err(DbError::Type(
                    "You cannot specify named parameters in two different objects".to_owned(),
                ));
            }
            value => {
                count += 1;
                bind_one(statement, count, value)?;
            }
        }
    }
    match count.cmp(&statement.parameter_count()) {
        std::cmp::Ordering::Less => Err(DbError::Range(TOO_FEW.to_owned())),
        std::cmp::Ordering::Greater => Err(DbError::Range(TOO_MANY.to_owned())),
        std::cmp::Ordering::Equal => Ok(()),
    }
}

/// A column as better-sqlite3 hands it to JavaScript: every number a double, text decoded with
/// U+FFFD for what is not UTF-8, a blob as `JSON.stringify` shows a `Buffer`.
fn column(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(n) => Value::Number(n as f64),
        ValueRef::Real(n) => Value::Number(n),
        ValueRef::Text(bytes) => Value::from(String::from_utf8_lossy(bytes).into_owned()),
        ValueRef::Blob(bytes) => {
            let mut buffer = Object::new();
            buffer.insert("type", "Buffer");
            buffer.insert(
                "data",
                bytes.iter().map(|b| f64::from(*b)).collect::<Vec<_>>(),
            );
            Value::Object(buffer)
        }
    }
}

/// Up to `limit` rows. The column names are read after a step and not before: the first step is
/// where SQLite prepares a statement again when another connection changed the schema.
fn collect(mut found: Rows<'_>, limit: usize) -> Result<Vec<Object>, DbError> {
    let mut names: Vec<String> = Vec::new();
    let mut out = Vec::new();
    while out.len() < limit {
        let Some(row) = found.next()? else { break };
        if out.is_empty() {
            let columns = row.as_ref().column_names();
            names = columns.into_iter().map(str::to_owned).collect();
        }
        let mut object = Object::new();
        for (i, name) in names.iter().enumerate() {
            object.insert(name.as_str(), column(row.get_ref(i)?));
        }
        out.push(object);
    }
    Ok(out)
}

fn rows(
    connection: &Connection,
    sql: &str,
    params: &[Value],
    limit: usize,
) -> Result<Vec<Object>, DbError> {
    // A text that cannot be prepared is no call: the original fails in `prepare`.
    let mut statement = connection.prepare_cached(sql)?;
    around(sql, || {
        bind(&mut statement, params)?;
        collect(statement.raw_query(), limit)
    })
}

/// `statement.get(...params)`: the first row.
pub fn get(
    connection: &Connection,
    sql: &str,
    params: &[Value],
) -> Result<Option<Object>, DbError> {
    Ok(rows(connection, sql, params, 1)?.pop())
}

/// `statement.all(...params)`.
pub fn all(connection: &Connection, sql: &str, params: &[Value]) -> Result<Vec<Object>, DbError> {
    rows(connection, sql, params, usize::MAX)
}

/// `statement.run(...params)`: the number of rows the statement changed.
pub fn run(connection: &Connection, sql: &str, params: &[Value]) -> Result<usize, DbError> {
    let mut statement = connection.prepare_cached(sql)?;
    around(sql, || {
        bind(&mut statement, params)?;
        Ok(statement.raw_execute()?)
    })
}

/// `statement.run(object)` for a statement with named parameters: each takes the property of its
/// name without the prefix. Properties no parameter names are left alone.
pub fn run_named(connection: &Connection, sql: &str, params: &Object) -> Result<usize, DbError> {
    let mut statement = connection.prepare_cached(sql)?;
    around(sql, || {
        statement.clear_bindings();
        for index in 1..=statement.parameter_count() {
            let name = statement.parameter_name(index).and_then(|n| n.get(1..));
            let Some(name) = name.map(str::to_owned) else {
                return Err(DbError::Range(TOO_FEW.to_owned()));
            };
            let Some(value) = params.get(name.as_str()) else {
                return Err(DbError::Range(format!(
                    "Missing named parameter \"{name}\""
                )));
            };
            bind_one(&mut statement, index, value)?;
        }
        Ok(statement.raw_execute()?)
    })
}

/// One parameter of [`run_bound`]: a value, or the bytes of a `Buffer`.
#[derive(Clone, Copy, Debug)]
pub enum Param<'a> {
    Value(&'a Value),
    Blob(&'a [u8]),
}

/// `statement.run(...params)` where a parameter is a `Buffer`, which no [`Value`] holds.
pub fn run_bound(
    connection: &Connection,
    sql: &str,
    params: &[Param<'_>],
) -> Result<usize, DbError> {
    let mut statement = connection.prepare_cached(sql)?;
    around(sql, || {
        statement.clear_bindings();
        match params.len().cmp(&statement.parameter_count()) {
            std::cmp::Ordering::Less => return Err(DbError::Range(TOO_FEW.to_owned())),
            std::cmp::Ordering::Greater => return Err(DbError::Range(TOO_MANY.to_owned())),
            std::cmp::Ordering::Equal => {}
        }
        for (index, param) in (1..).zip(params) {
            match param {
                Param::Value(value) => bind_one(&mut statement, index, value)?,
                Param::Blob(bytes) => statement
                    .raw_bind_parameter(index, ToSqlOutput::Borrowed(ValueRef::Blob(bytes)))?,
            }
        }
        Ok(statement.raw_execute()?)
    })
}

/// `database.exec(sql)`.
pub fn exec(connection: &Connection, sql: &str) -> Result<(), DbError> {
    around(sql, || Ok(connection.execute_batch(sql)?))
}

/// `database.prepare(sql)`, kept for later: a statement that cannot be prepared fails here.
pub fn check(connection: &Connection, sql: &str) -> Result<(), DbError> {
    connection.prepare_cached(sql)?;
    Ok(())
}

/// `database.pragma(source)`.
pub fn pragma(connection: &Connection, source: &str) -> Result<Vec<Object>, DbError> {
    let sql = format!("PRAGMA {source}");
    let mut statement = connection.prepare(&sql)?;
    around(&sql, || collect(statement.raw_query(), usize::MAX))
}
