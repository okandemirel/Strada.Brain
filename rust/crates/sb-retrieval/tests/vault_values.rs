//! Fixture values to the vault's types and back.

#![allow(dead_code, clippy::unwrap_used)]

use sb_contracts::vault::vault_interface::{
    VaultChunk, VaultEdge, VaultFile, VaultSymbol, VaultWikilink,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::{number, object, to_number};

pub fn member<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.as_object()
        .and_then(|o| o.get(key))
        .unwrap_or_else(|| panic!("no member {key}"))
}

pub fn optional<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().unwrap().get(key)
}

pub fn js(v: &Value) -> &JsString {
    v.as_str().unwrap()
}

pub fn text(v: &Value) -> String {
    js(v).to_string_lossy()
}

pub fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap()
}

fn field(v: &Value, key: &str) -> String {
    text(member(v, key))
}

fn num(v: &Value, key: &str) -> f64 {
    to_number(member(v, key))
}

pub fn file(v: &Value) -> VaultFile {
    VaultFile {
        path: field(v, "path"),
        blob_hash: field(v, "blobHash"),
        mtime_ms: num(v, "mtimeMs"),
        size: num(v, "size"),
        lang: field(v, "lang").as_str().into(),
        kind: field(v, "kind").as_str().into(),
        indexed_at: num(v, "indexedAt"),
    }
}

pub fn chunk(v: &Value) -> VaultChunk {
    VaultChunk {
        chunk_id: field(v, "chunkId"),
        path: field(v, "path"),
        start_line: num(v, "startLine"),
        end_line: num(v, "endLine"),
        content: js(member(v, "content")).clone(),
        token_count: num(v, "tokenCount"),
    }
}

pub fn symbol(v: &Value) -> VaultSymbol {
    VaultSymbol {
        symbol_id: field(v, "symbolId"),
        path: field(v, "path"),
        kind: field(v, "kind").as_str().into(),
        name: field(v, "name"),
        display: field(v, "display"),
        start_line: num(v, "startLine"),
        end_line: num(v, "endLine"),
        doc: optional(v, "doc").and_then(|d| d.as_str().cloned()),
    }
}

pub fn edge(v: &Value) -> VaultEdge {
    VaultEdge {
        from_symbol: field(v, "fromSymbol"),
        to_symbol: field(v, "toSymbol"),
        kind: field(v, "kind").as_str().into(),
        at_line: num(v, "atLine"),
        resolved: optional(v, "resolved")
            .and_then(Value::as_str)
            .map(|r| r.to_string_lossy().as_str().into()),
    }
}

pub fn wikilink(v: &Value) -> VaultWikilink {
    VaultWikilink {
        from_note: field(v, "fromNote"),
        target: field(v, "target"),
        resolved: member(v, "resolved") == &Value::Bool(true),
        original_target: optional(v, "originalTarget")
            .map(|t| t.as_str().map(JsString::to_string_lossy)),
    }
}

pub fn chunk_value(c: &VaultChunk) -> Value {
    object([
        ("chunkId", c.chunk_id.as_str().into()),
        ("path", c.path.as_str().into()),
        ("startLine", number(c.start_line)),
        ("endLine", number(c.end_line)),
        ("content", Value::String(c.content.clone())),
        ("tokenCount", number(c.token_count)),
    ])
}

pub fn file_value(f: &VaultFile) -> Value {
    object([
        ("path", f.path.as_str().into()),
        ("blobHash", f.blob_hash.as_str().into()),
        ("mtimeMs", number(f.mtime_ms)),
        ("size", number(f.size)),
        ("lang", f.lang.as_str().into()),
        ("kind", f.kind.as_str().into()),
        ("indexedAt", number(f.indexed_at)),
    ])
}

pub fn symbol_value(s: &VaultSymbol) -> Value {
    let mut out = Object::new();
    out.insert("symbolId", s.symbol_id.as_str());
    out.insert("path", s.path.as_str());
    out.insert("kind", s.kind.as_str());
    out.insert("name", s.name.as_str());
    out.insert("display", s.display.as_str());
    out.insert("startLine", number(s.start_line));
    out.insert("endLine", number(s.end_line));
    out.insert("doc", s.doc.clone().map_or(Value::Null, Value::String));
    Value::Object(out)
}

pub fn edge_value(e: &VaultEdge) -> Value {
    let mut out = Object::new();
    out.insert("fromSymbol", e.from_symbol.as_str());
    out.insert("toSymbol", e.to_symbol.as_str());
    out.insert("kind", e.kind.as_str());
    out.insert("atLine", number(e.at_line));
    if let Some(r) = &e.resolved {
        out.insert("resolved", r.as_str());
    }
    Value::Object(out)
}

pub fn wikilink_value(w: &VaultWikilink) -> Value {
    let mut out = Object::new();
    out.insert("fromNote", w.from_note.as_str());
    out.insert("target", w.target.as_str());
    out.insert("resolved", Value::Bool(w.resolved));
    if let Some(original) = &w.original_target {
        out.insert(
            "originalTarget",
            original.as_deref().map_or(Value::Null, Value::from),
        );
    }
    Value::Object(out)
}
