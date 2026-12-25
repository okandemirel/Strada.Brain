//! `vault/symbol-extractor/symbol-extractor.interface.ts`.

use sb_js::JsString;
use sb_js::json::Object;

use crate::AppError;
use crate::str_union::str_union;
use crate::vault::vault_interface::{VaultEdge, VaultSymbol, VaultWikilink};

str_union!(ExtractLang {
    Typescript = "typescript",
    Csharp = "csharp",
    Markdown = "markdown",
});

#[derive(Clone, Debug, PartialEq)]
pub struct ExtractInput {
    /// Vault-relative.
    pub path: String,
    pub content: JsString,
    pub lang: ExtractLang,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExtractOutput {
    pub symbols: Vec<VaultSymbol>,
    pub edges: Vec<VaultEdge>,
    pub wikilinks: Vec<VaultWikilink>,
    /// Name to text.
    pub frontmatter: Option<Object>,
    pub tags: Option<Vec<String>>,
}

#[async_trait::async_trait(?Send)]
pub trait ISymbolExtractor {
    fn lang(&self) -> ExtractLang;

    async fn extract(&self, input: ExtractInput) -> Result<ExtractOutput, AppError>;
}
