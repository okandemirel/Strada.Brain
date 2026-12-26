//! `withParsedTree` of `vault/symbol-extractor/tree-sitter-loader.ts`, on `sb_grammars`: the
//! same awaits in the same order around a parse that gives the tree `web-tree-sitter` gives.

use std::cell::Cell;
use std::future::ready;

use sb_contracts::AppError;
use sb_grammars::{CSHARP, TYPESCRIPT};
use sb_js::{JsError, JsString};
use sb_rt::start;
use tree_sitter::Node;

/// `TreeSitterLang`.
#[derive(Clone, Copy)]
pub(super) enum Language {
    Typescript,
    Csharp,
}

thread_local! {
    /// The languages loaded, a bit each.
    static LOADED: Cell<u8> = const { Cell::new(0) };
}

/// The module's import and `Parser.init()`, which have nothing left to load here.
async fn get_module() {}

async fn get_lang(language: Language) {
    let bit = 1_u8 << language as u8;
    if LOADED.get() & bit != 0 {
        return;
    }
    start(get_module()).await;
    ready(()).await; // `Language.load`
    LOADED.set(LOADED.get() | bit);
}

async fn load_language_parser(language: Language) {
    start(get_module()).await;
    start(get_lang(language)).await;
}

/// Parses `content` and hands the root node to `visit`.
pub(super) async fn with_parsed_tree<T>(
    language: Language,
    content: &JsString,
    visit: impl FnOnce(Source<'_>, Node<'_>) -> Result<T, JsError>,
) -> Result<T, AppError> {
    start(load_language_parser(language)).await;
    let grammar = match language {
        Language::Typescript => TYPESCRIPT,
        Language::Csharp => CSHARP,
    };
    let tree = sb_grammars::parse(grammar, content.units()).map_err(|aborted| AppError {
        name: sb_grammars::Aborted::NAME.to_owned(),
        ..AppError::new(aborted.to_string())
    })?;
    visit(Source(content.units()), tree.root_node()).map_err(thrown)
}

pub(super) fn thrown(error: JsError) -> AppError {
    AppError {
        name: format!("{:?}", error.kind),
        ..AppError::new(error.message)
    }
}

/// `content.split('\n').length`.
pub(super) fn line_count(content: &[u16]) -> f64 {
    (content.iter().filter(|&&u| u == u16::from(b'\n')).count() + 1) as f64
}

/// The text the tree was made from. The tree's offsets are bytes, two to a code unit.
#[derive(Clone, Copy)]
pub struct Source<'a>(&'a [u16]);

impl<'a> Source<'a> {
    /// `node.text`.
    pub fn units(self, node: Node<'_>) -> &'a [u16] {
        self.0
            .get(node.start_byte() / 2..node.end_byte() / 2)
            .unwrap_or_default()
    }

    pub(super) fn text(self, node: Node<'_>) -> String {
        String::from_utf16_lossy(self.units(node))
    }
}

/// `node.startPosition.row + 1`.
pub(super) fn first_line(node: Node<'_>) -> f64 {
    (node.start_position().row + 1) as f64
}

pub(super) fn last_line(node: Node<'_>) -> f64 {
    (node.end_position().row + 1) as f64
}

/// `namedChild(0)` to `namedChild(namedChildCount - 1)`.
pub(super) fn named_children(node: Node<'_>) -> Vec<Node<'_>> {
    node.named_children(&mut node.walk()).collect()
}

/// `withParsedTree("csharp", content, visit)`, for a caller in another crate.
pub async fn with_csharp_tree<T>(
    content: &JsString,
    visit: impl FnOnce(Source<'_>, Node<'_>) -> Result<T, JsError>,
) -> Result<T, AppError> {
    with_parsed_tree(Language::Csharp, content, visit).await
}
