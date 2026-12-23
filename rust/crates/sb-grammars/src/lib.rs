//! The two tree-sitter grammars the app loads (`src/vault/symbol-extractor/tree-sitter-loader.ts`),
//! compiled from the C sources in `node_modules`, and the one way to parse with them that gives
//! the tree `web-tree-sitter` gives.

use tree_sitter::{Parser, Point, Tree};
use tree_sitter_language::LanguageFn;

#[allow(unsafe_code)] // FFI: the entry point of each generated parser, returning its static tables.
mod ffi {
    unsafe extern "C" {
        pub fn tree_sitter_c_sharp() -> *const ();
        pub fn tree_sitter_typescript() -> *const ();
    }
}

/// `tree-sitter-c-sharp`.
#[allow(unsafe_code)] // FFI: the function is a generated parser's entry point, as `from_raw` asks.
pub const CSHARP: LanguageFn = unsafe { LanguageFn::from_raw(ffi::tree_sitter_c_sharp) };

/// The `typescript` grammar of `tree-sitter-typescript`. The original loads no TSX grammar:
/// `.tsx` files are parsed with this one too.
#[allow(unsafe_code)] // FFI: the function is a generated parser's entry point, as `from_raw` asks.
pub const TYPESCRIPT: LanguageFn = unsafe { LanguageFn::from_raw(ffi::tree_sitter_typescript) };

/// How many UTF-16 units `web-tree-sitter` hands the lexer at a time. It is part of the result: a
/// surrogate pair that straddles the end of a chunk is lexed as two lone halves.
pub const CHUNK_UNITS: usize = 5119;

/// `parser.parse(source)` of `web-tree-sitter`. Offsets and columns of the tree are in bytes,
/// twice what Node reports.
///
/// Use this, not `Parser::parse` or `Parser::parse_utf16_le`: those lex the text in one piece.
pub fn parse(parser: &mut Parser, source: &[u16]) -> Option<Tree> {
    parser.parse_utf16_le_with_options(&mut |at, _: Point| chunk(source, at), None, None)
}

fn chunk(source: &[u16], at: usize) -> &[u16] {
    let rest = source.get(at..).unwrap_or_default();
    rest.get(..CHUNK_UNITS).unwrap_or(rest)
}
