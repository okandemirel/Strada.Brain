//! The symbol graph: callers, symbols by name, backlinks.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::vault::vault_interface::{EdgeKind, VaultBacklinks, VaultEdge, VaultSymbol};
use sb_js::jsre;
use sb_rt::start;

use super::super::vault_core::VaultCore;

/// Caps the name fallback, so that a common name does not fan out.
const FALLBACK_LIMIT: usize = 50;

/// `s.replace(/pattern/u, '')`.
fn without(s: &str, pattern: &str) -> String {
    let units = |t: &str| t.encode_utf16().collect::<Vec<u16>>();
    // The patterns are constants that compile.
    match jsre::RegExp::new(&units(pattern), "u") {
        Ok(mut re) => String::from_utf16_lossy(&jsre::replace(&units(s), &mut re, &[])),
        Err(_) => s.to_owned(),
    }
}

/// The bare callable name an id or an edge target ends in, with any signature and generic arity
/// removed.
fn callable_tail_of(id: &str) -> String {
    let tail = id.rsplit("::").next().unwrap_or_default();
    let bare = without(&without(tail, r"\(.*\)$"), r"`\d+$");
    bare.rsplit('.').next().unwrap_or_default().to_owned()
}

/// The first calls edges whose target `matches`.
fn fallback(core: &VaultCore, matches: impl Fn(&str) -> bool) -> Result<Vec<VaultEdge>, AppError> {
    Ok(core
        .cached_edges()?
        .iter()
        .filter(|e| e.kind == EdgeKind::Calls && matches(&e.to_symbol))
        .take(FALLBACK_LIMIT)
        .cloned()
        .collect())
}

/// `UnityProjectVault.findCallers`: handles signature and overload ids.
pub(crate) fn find_callers(core: &VaultCore, symbol_id: &str) -> Result<Vec<VaultEdge>, AppError> {
    let direct = core.store.find_callers_of(symbol_id)?;
    if !direct.is_empty() {
        return Ok(direct);
    }
    // A method id may or may not carry its signature: asked without one, the overloads answer.
    let short = callable_tail_of(symbol_id);
    // A signed id is an exact question.
    if short.is_empty() || symbol_id.contains('(') {
        return Ok(Vec::new());
    }
    let (signed, generic) = (format!("{symbol_id}("), format!("{symbol_id}`"));
    let overloads: Vec<VaultSymbol> = core
        .store
        .find_symbols_by_name(&short, None)?
        .into_iter()
        .filter(|s| s.symbol_id.starts_with(&signed) || s.symbol_id.starts_with(&generic))
        .collect();
    let mut from_overloads = Vec::new();
    for symbol in &overloads {
        from_overloads.extend(core.store.find_callers_of(&symbol.symbol_id)?);
    }
    if !from_overloads.is_empty() {
        return Ok(from_overloads);
    }
    fallback(core, |to| callable_tail_of(to) == short)
}

/// How a vault matches ids in `findCallers`.
pub(crate) type FindCallers = fn(&VaultCore, &str) -> Result<Vec<VaultEdge>, AppError>;

/// `listBacklinks`: wikilinks to the path and code callers of its symbols.
pub(crate) async fn list_backlinks(
    core: Rc<VaultCore>,
    path: String,
    callers_of: FindCallers,
) -> Result<VaultBacklinks, AppError> {
    let wikilinks = core.store.list_wikilinks_to(&path)?;
    let symbols = core.store.list_symbols_for_path(&path)?;
    let mut callers = Vec::new();
    for symbol in symbols {
        let core = core.clone();
        let found = start(async move { callers_of(&core, &symbol.symbol_id) }).await?;
        callers.extend(found);
    }
    Ok(VaultBacklinks { wikilinks, callers })
}
