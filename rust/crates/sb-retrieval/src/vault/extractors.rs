//! `getExtractorFor`, with the place where the crate's tests put an extractor of their own.

use sb_codeintel::vault::symbol_extractor::index;
use sb_contracts::vault::symbol_extractor::symbol_extractor_interface::ISymbolExtractor;
use sb_contracts::vault::vault_interface::VaultFileLang;

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    static STAND_IN: std::cell::Cell<Option<&'static dyn ISymbolExtractor>> = const {
        std::cell::Cell::new(None)
    };
}

/// Every language that has an extractor gets this one instead, on this thread.
#[cfg(any(test, feature = "test-hooks"))]
pub fn set_extractor_stand_in(extractor: Option<&'static dyn ISymbolExtractor>) {
    STAND_IN.set(extractor);
}

pub(crate) fn get_extractor_for(lang: &VaultFileLang) -> Option<&'static dyn ISymbolExtractor> {
    let found = index::get_extractor_for(lang);
    #[cfg(any(test, feature = "test-hooks"))]
    let found = found.map(|own| STAND_IN.get().unwrap_or(own));
    found
}
