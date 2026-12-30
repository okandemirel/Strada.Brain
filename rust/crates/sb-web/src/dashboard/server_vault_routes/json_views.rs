//! What the vault answers look like as JSON: the members, in the order the vaults make them.

use sb_contracts::vault::vault_interface::{
    VaultBacklinks, VaultEdge, VaultQueryResult, VaultStats, VaultSymbol, VaultSyncResult,
    VaultWikilink,
};
use sb_js::json::{Object, Value};

use super::super::server_types::object;

fn number_or_null(value: Option<f64>) -> Value {
    value.map_or(Value::Null, Value::Number)
}

fn array<T>(items: &[T], view: impl Fn(&T) -> Value) -> Value {
    Value::Array(items.iter().map(view).collect())
}

pub(super) fn stats(stats: &VaultStats) -> Object {
    let mut out = Object::new();
    out.insert("fileCount", Value::Number(stats.file_count));
    out.insert("symbolCount", Value::Number(stats.symbol_count));
    out.insert("chunkCount", Value::Number(stats.chunk_count));
    out.insert("lastIndexedAt", number_or_null(stats.last_indexed_at));
    out.insert("dbBytes", Value::Number(stats.db_bytes));
    out
}

pub(super) fn query_result(result: &VaultQueryResult) -> Value {
    let hits = array(&result.hits, |hit| {
        let chunk = &hit.chunk;
        object([
            (
                "chunk",
                object([
                    ("chunkId", chunk.chunk_id.as_str().into()),
                    ("path", chunk.path.as_str().into()),
                    ("startLine", Value::Number(chunk.start_line)),
                    ("endLine", Value::Number(chunk.end_line)),
                    ("content", chunk.content.clone().into()),
                    ("tokenCount", Value::Number(chunk.token_count)),
                ]),
            ),
            (
                "scores",
                object([
                    ("fts", number_or_null(hit.scores.fts)),
                    ("hnsw", number_or_null(hit.scores.hnsw)),
                    ("rrf", Value::Number(hit.scores.rrf)),
                ]),
            ),
        ])
    });
    object([
        ("hits", hits),
        ("budgetUsed", Value::Number(result.budget_used)),
        ("truncated", Value::Bool(result.truncated)),
    ])
}

pub(super) fn symbols(symbols: &[VaultSymbol]) -> Value {
    array(symbols, |s| {
        object([
            ("symbolId", s.symbol_id.as_str().into()),
            ("path", s.path.as_str().into()),
            ("kind", s.kind.as_str().into()),
            ("name", s.name.as_str().into()),
            ("display", s.display.as_str().into()),
            ("startLine", Value::Number(s.start_line)),
            ("endLine", Value::Number(s.end_line)),
            ("doc", s.doc.clone().map_or(Value::Null, Value::from)),
        ])
    })
}

pub(super) fn edges(edges: &[VaultEdge]) -> Value {
    array(edges, |e| {
        let mut out = Object::new();
        out.insert("fromSymbol", Value::from(e.from_symbol.as_str()));
        out.insert("toSymbol", Value::from(e.to_symbol.as_str()));
        out.insert("kind", Value::from(e.kind.as_str()));
        out.insert("atLine", Value::Number(e.at_line));
        if let Some(resolved) = &e.resolved {
            out.insert("resolved", Value::from(resolved.as_str()));
        }
        Value::Object(out)
    })
}

fn wikilink(link: &VaultWikilink) -> Value {
    let mut out = Object::new();
    out.insert("fromNote", Value::from(link.from_note.as_str()));
    out.insert("target", Value::from(link.target.as_str()));
    out.insert("resolved", Value::Bool(link.resolved));
    if let Some(original) = &link.original_target {
        out.insert(
            "originalTarget",
            original.as_deref().map_or(Value::Null, Value::from),
        );
    }
    Value::Object(out)
}

pub(super) fn backlinks(links: &VaultBacklinks) -> Value {
    object([
        ("wikilinks", array(&links.wikilinks, wikilink)),
        ("callers", edges(&links.callers)),
    ])
}

/// The allow list of the sync answer: a new member must be added here to be sent, and the
/// raw canvas failure text never is.
pub(super) fn sync_response(result: &VaultSyncResult) -> Value {
    let mut out = Object::new();
    out.insert("changed", Value::Number(result.changed));
    out.insert("durationMs", Value::Number(result.duration_ms));
    out.insert("failed", Value::Number(result.failed));
    if let Some(canvas) = &result.canvas {
        let canvas = if canvas.ok {
            object([("ok", Value::Bool(true))])
        } else {
            object([
                ("ok", Value::Bool(false)),
                ("error", "canvas regeneration failed".into()),
            ])
        };
        out.insert("canvas", canvas);
    }
    Value::Object(out)
}
