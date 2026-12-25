//! Symbols, edges and the link from an edge's name to the one symbol that carries it.

use sb_contracts::vault::vault_interface::{
    EdgeKind, SymbolKind, VaultEdge, VaultEdgeResolved, VaultSymbol,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_sqlite::DbError;

use super::super::error::VaultError;
use super::schema_migrations::{SET_META, get_meta};
use super::{Session, SqliteVaultStore, Stmt, number, object, optional_text, text};

const UNRESOLVED_MARKER: &str = "::unresolved::";

/// `[A-Za-z_$][\w$]*`.
fn is_identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_' || b == b'$')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$')
}

/// The bare identifier an unresolved edge target names: `helper` of
/// `typescript::unresolved::./a.js#helper`, `UI` of `csharp::unresolved::UnityEngine.UI`.
/// Nothing for a module path, a generic, or a target that is a symbol id already.
pub fn unresolved_tail_name(to_symbol: &str) -> Option<String> {
    let (_, mut tail) = to_symbol.split_once(UNRESOLVED_MARKER)?;
    if let Some((_, after)) = tail.rsplit_once('#') {
        tail = after;
    } else if tail.contains('/') {
        return None;
    }
    if let Some((_, after)) = tail.rsplit_once('.') {
        tail = after;
    }
    is_identifier(tail).then(|| tail.to_owned())
}

/// Exactly one indexed symbol called `name` claims every edge that names it; with none or
/// several the edges are unlinked. Runs inside the caller's transaction.
pub(super) fn relink_name(session: &Session<'_>, name: &str) -> Result<(), DbError> {
    if !is_identifier(name) {
        return Ok(());
    }
    let name_value = Value::from(name);
    let rows = session.all(Stmt::SymbolIdsNamed, std::slice::from_ref(&name_value))?;
    match rows.as_slice() {
        [only] => session.run(
            Stmt::LinkEdgesByName,
            &[
                only.get("symbol_id").cloned().unwrap_or_default(),
                name_value,
            ],
        )?,
        _ => session.run(Stmt::UnlinkEdgesByName, &[name_value])?,
    };
    Ok(())
}

/// Once, for a database indexed before the link columns: fills them for every edge.
pub(super) fn link_legacy_edges_if_stale(session: &Session<'_>) -> Result<(), DbError> {
    const EDGE_LINK_VERSION: &str = "1";
    if get_meta(session, "edge_link_version")?.as_deref() == Some(EDGE_LINK_VERSION) {
        return Ok(());
    }
    let connection = session.connection;
    session.transaction(|| {
        let targets = sb_sqlite::all(
            connection,
            "SELECT DISTINCT to_symbol FROM vault_edges WHERE to_name IS NULL",
            &[],
        )?;
        const SET_NAME: &str = "UPDATE vault_edges SET to_name = ? WHERE to_symbol = ?";
        sb_sqlite::check(connection, SET_NAME)?;
        for target in &targets {
            let to_symbol = text(target, "to_symbol");
            if let Some(name) = unresolved_tail_name(&to_symbol) {
                sb_sqlite::run(
                    connection,
                    SET_NAME,
                    &[Value::from(name.as_str()), Value::from(to_symbol.as_str())],
                )?;
            }
        }
        let names = sb_sqlite::all(
            connection,
            "SELECT DISTINCT to_name FROM vault_edges WHERE to_name IS NOT NULL",
            &[],
        )?;
        for row in &names {
            relink_name(session, &text(row, "to_name"))?;
        }
        sb_sqlite::run(
            connection,
            SET_META,
            &[
                Value::from("edge_link_version"),
                Value::from(EDGE_LINK_VERSION),
            ],
        )?;
        Ok(())
    })
}

pub(super) fn symbol_names_for_path(
    session: &Session<'_>,
    path: &str,
) -> Result<Vec<String>, DbError> {
    let rows = session.all(Stmt::SymbolNamesByPath, &[Value::from(path)])?;
    Ok(rows.iter().map(|r| text(r, "name")).collect())
}

pub(super) fn write_symbol(session: &Session<'_>, s: &VaultSymbol) -> Result<(), DbError> {
    session.run_named(
        Stmt::UpsertSymbol,
        &object([
            ("symbolId", Value::from(s.symbol_id.as_str())),
            ("path", Value::from(s.path.as_str())),
            ("kind", Value::from(s.kind.as_str())),
            ("name", Value::from(s.name.as_str())),
            ("display", Value::from(s.display.as_str())),
            ("startLine", Value::Number(s.start_line)),
            ("endLine", Value::Number(s.end_line)),
            ("doc", s.doc.clone().map_or(Value::Null, Value::String)),
        ]),
    )?;
    Ok(())
}

/// The edge as extracted; gives the name it asks to have linked.
pub(super) fn write_edge(session: &Session<'_>, e: &VaultEdge) -> Result<Option<String>, DbError> {
    let to_name = unresolved_tail_name(&e.to_symbol);
    let (name_value, resolution) = match &to_name {
        Some(name) => (Value::from(name.as_str()), Value::Null),
        None => (Value::Null, Value::from("exact")),
    };
    session.run_named(
        Stmt::UpsertEdge,
        &object([
            ("fromSymbol", Value::from(e.from_symbol.as_str())),
            ("toSymbol", Value::from(e.to_symbol.as_str())),
            ("kind", Value::from(e.kind.as_str())),
            ("atLine", Value::Number(e.at_line)),
            ("toName", name_value),
            ("resolution", resolution),
        ]),
    )?;
    Ok(to_name)
}

fn map_symbol(row: &Object) -> VaultSymbol {
    VaultSymbol {
        symbol_id: text(row, "symbol_id"),
        path: text(row, "path"),
        kind: SymbolKind::from(text(row, "kind").as_str()),
        name: text(row, "name"),
        display: text(row, "display"),
        start_line: number(row, "start_line"),
        end_line: number(row, "end_line"),
        doc: match row.get("doc") {
            Some(Value::String(s)) => Some(s.clone()),
            _ => optional_text(row, "doc").map(|s| JsString::from(s.as_str())),
        },
    }
}

fn map_edge(row: &Object) -> VaultEdge {
    let resolved_to = optional_text(row, "resolved_to");
    let stored = optional_text(row, "resolution");
    let to_symbol = text(row, "to_symbol");
    let resolved = if resolved_to.as_deref().is_some_and(|r| !r.is_empty()) {
        Some(if stored.as_deref() == Some("exact") {
            VaultEdgeResolved::Exact
        } else {
            VaultEdgeResolved::Heuristic
        })
    } else if to_symbol.contains(UNRESOLVED_MARKER) {
        None
    } else {
        Some(VaultEdgeResolved::Exact)
    };
    VaultEdge {
        from_symbol: text(row, "from_symbol"),
        to_symbol: resolved_to.unwrap_or(to_symbol),
        kind: EdgeKind::from(text(row, "kind").as_str()),
        at_line: number(row, "at_line"),
        resolved,
    }
}

impl SqliteVaultStore {
    pub fn list_symbols_for_path(&self, path: &str) -> Result<Vec<VaultSymbol>, VaultError> {
        let path = Value::from(path);
        let rows = self
            .require(Stmt::ListSymbolsByPath, "all")?
            .with(move |s| s.all(Stmt::ListSymbolsByPath, &[path]))?;
        Ok(rows.iter().map(map_symbol).collect())
    }

    /// `findSymbolsByName(name, limit = 20)`.
    pub fn find_symbols_by_name(
        &self,
        name: &str,
        limit: Option<f64>,
    ) -> Result<Vec<VaultSymbol>, VaultError> {
        let params = [Value::from(name), Value::Number(limit.unwrap_or(20.0))];
        let rows = self
            .require(Stmt::FindSymbolsByName, "all")?
            .with(move |s| s.all(Stmt::FindSymbolsByName, &params))?;
        Ok(rows.iter().map(map_symbol).collect())
    }

    /// Callers through the derived link, or through a target that is the symbol id itself.
    pub fn find_callers_of(&self, symbol_id: &str) -> Result<Vec<VaultEdge>, VaultError> {
        let id = Value::from(symbol_id);
        let rows = self
            .require(Stmt::FindCallers, "all")?
            .with(move |s| s.all(Stmt::FindCallers, &[id.clone(), id]))?;
        Ok(rows.iter().map(map_edge).collect())
    }

    pub fn list_edges(&self) -> Result<Vec<VaultEdge>, VaultError> {
        let rows = self
            .require(Stmt::ListEdgesAll, "all")?
            .with(|s| s.all(Stmt::ListEdgesAll, &[]))?;
        Ok(rows.iter().map(map_edge).collect())
    }
}
