//! `graph.canvas`: written from the store, read back for the portal.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::{self, Object, Value};
use sb_rt::common::atomic_file::{AtomicWriteOptions, write_file_atomic};
use sb_rt::start;

use crate::vault::discovery::answered;

use super::super::canvas_generator::build_canvas;
use super::super::node;
use super::super::vault_core::{VaultCore, meta, reentrancy, warn};

/// The canvas of everything indexed, as the JSON to write.
pub(crate) fn serialized_canvas(core: &VaultCore) -> Result<String, AppError> {
    let files = core.store.list_files(None)?;
    let mut symbols = Vec::new();
    for file in &files {
        symbols.extend(core.store.list_symbols_for_path(&file.path)?);
    }
    let edges = core.store.list_edges()?;
    let wikilinks = core.store.list_wikilinks()?;
    let canvas = build_canvas(&symbols, &edges, &files, &wikilinks);
    json::stringify_pretty(&canvas.to_value(), "  ").map_err(|e| AppError::new(e.message))
}

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    static FAIL_WRITES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Makes every canvas write of this thread fail as a real one does, with an error that names the
/// path, until it is turned off again.
#[cfg(any(test, feature = "test-hooks"))]
pub fn fail_canvas_writes(fail: bool) {
    FAIL_WRITES.set(fail);
}

/// Writes through a temporary file of its own, so that a reader never sees half a document.
pub(crate) async fn publish(path: String, text: String) -> Result<(), AppError> {
    #[cfg(any(test, feature = "test-hooks"))]
    if FAIL_WRITES.get() {
        return Err(AppError::new(format!(
            "EISDIR: illegal operation on a directory, open '{path}.tmp'"
        )));
    }
    write_file_atomic(&path, text.as_bytes(), AtomicWriteOptions::default())
        .await
        .map_err(|error| {
            let mut out = AppError::new(error.to_string());
            out.code = error.code().map(str::to_owned);
            out
        })
}

/// `UnityProjectVault.regenerateCanvas`: a failure is logged, never thrown.
pub(crate) async fn regenerate(core: Rc<VaultCore>) -> Result<(), AppError> {
    let held = core.clone();
    let run = core.canvas_lock.run(move || async move {
        let written = match serialized_canvas(&held) {
            Ok(text) => start(publish(held.canvas_path.clone(), text)).await,
            Err(error) => Err(error),
        };
        if let Err(error) = written {
            warn(
                &format!("[vault {}] canvas regen failed", held.id),
                Some(meta([("error", error.message.into())])),
            );
        }
    });
    run.await.map_err(reentrancy)
}

/// `readCanvas`: an empty graph where the file cannot be read.
pub(crate) async fn read_canvas(core: Rc<VaultCore>) -> Result<Value, AppError> {
    let parsed = answered(node::read_utf8(&core.canvas_path))
        .await
        .ok()
        .and_then(|raw| json::parse(&raw).ok());
    Ok(parsed.unwrap_or_else(|| {
        let mut empty = Object::new();
        empty.insert("nodes", Value::Array(Vec::new()));
        empty.insert("edges", Value::Array(Vec::new()));
        Value::Object(empty)
    }))
}
