//! `vault/symbol-extractor/index.ts`.

use sb_contracts::vault::symbol_extractor::symbol_extractor_interface::ISymbolExtractor;
use sb_contracts::vault::vault_interface::VaultFileLang;

pub use super::csharp_extractor::CSharpSymbolExtractor;
pub use super::markdown_extractor::MarkdownSymbolExtractor;
pub use super::typescript_extractor::TypeScriptSymbolExtractor;

/// The extractor of a language, if it has one.
pub fn get_extractor_for(lang: &VaultFileLang) -> Option<&'static dyn ISymbolExtractor> {
    match lang {
        VaultFileLang::Typescript => Some(&TypeScriptSymbolExtractor),
        VaultFileLang::Csharp => Some(&CSharpSymbolExtractor),
        VaultFileLang::Markdown => Some(&MarkdownSymbolExtractor),
        _ => None,
    }
}
