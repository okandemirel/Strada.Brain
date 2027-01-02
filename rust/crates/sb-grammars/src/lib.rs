//! The two tree-sitter grammars the app loads (`src/vault/symbol-extractor/tree-sitter-loader.ts`),
//! compiled from the C sources in `node_modules`, and the one way to parse with them that gives
//! the tree `web-tree-sitter` gives, or gives up as it does when its memory runs out.

use std::fmt;
use std::sync::Once;

use tree_sitter::Tree;
use tree_sitter_language::LanguageFn;

#[allow(unsafe_code)] // FFI: the generated parsers' entry points, and `memory.c`.
mod ffi {
    use std::ffi::c_void;

    use tree_sitter::ffi::{TSLanguage, TSTree};

    unsafe extern "C" {
        pub fn tree_sitter_c_sharp() -> *const ();
        pub fn tree_sitter_typescript() -> *const ();

        pub fn sb_ts_malloc(size: usize) -> *mut c_void;
        pub fn sb_ts_calloc(count: usize, size: usize) -> *mut c_void;
        pub fn sb_ts_realloc(block: *mut c_void, size: usize) -> *mut c_void;
        pub fn sb_ts_free(block: *mut c_void);
        pub safe fn sb_ts_live_blocks() -> isize;
        pub fn sb_ts_parse(
            language: *const TSLanguage,
            units: *const u16,
            length: usize,
            chunk: usize,
            limit: usize,
            peak: *mut usize,
        ) -> *mut TSTree;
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

/// The most a parse may hold at once, 2.5 GiB. It stands for the 2 GiB that the heap of
/// `web-tree-sitter.wasm` cannot grow past: what holds pointers is larger here, and inputs Node
/// still parses were measured at up to 1.17 times 2 GiB. The margin goes one way: some inputs
/// that Node gives up on are parsed here.
pub const MEMORY_LIMIT: usize = 5 << 29;

/// What `web-tree-sitter` throws when the parser needs more than its heap holds. Text such as
/// `a<a<a<`, a few tens of kilobytes of it, needs memory that grows with its length squared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Aborted;

impl Aborted {
    /// The thrown error's `name`.
    pub const NAME: &str = "RuntimeError";
    /// The thrown error's `message`.
    pub const MESSAGE: &str = "Aborted(). Build with -sASSERTIONS for more info.";
}

impl fmt::Display for Aborted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(Self::MESSAGE)
    }
}

impl std::error::Error for Aborted {}

/// `parser.parse(source)` of `web-tree-sitter` with a fresh parser, as `withParsedTree` of the
/// original makes one for every call. Offsets and columns of the tree are in bytes, twice what
/// Node reports.
///
/// Use this, not a `Parser` of your own: `Parser::parse` and `parse_utf16_le` lex the text in one
/// piece, and nothing bounds their memory. There is no limit on time, as in the original.
///
/// # Errors
///
/// [`Aborted`] when the parse needs more than [`MEMORY_LIMIT`]. What it held is freed.
pub fn parse(language: LanguageFn, source: &[u16]) -> Result<Tree, Aborted> {
    parse_within(language, source, MEMORY_LIMIT)
        .0
        .ok_or_else(|| {
            // The line the WebAssembly runtime writes before it throws.
            sb_log::patient::console_error("Aborted()");
            Aborted
        })
}

/// How many blocks tree-sitter holds that this thread allocated, the trees of [`parse`]
/// included.
#[must_use]
pub fn live_blocks() -> isize {
    ffi::sb_ts_live_blocks()
}

/// Gives tree-sitter the allocator of `memory.c`, once.
#[allow(unsafe_code)] // FFI: the four replace malloc, calloc, realloc and free one for one.
fn count_allocations() {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| unsafe {
        tree_sitter::set_allocator(
            Some(ffi::sb_ts_malloc),
            Some(ffi::sb_ts_calloc),
            Some(ffi::sb_ts_realloc),
            Some(ffi::sb_ts_free),
        );
    });
}

/// The tree, if parsing holds at most `limit` bytes, and the most it held.
#[allow(unsafe_code)] // FFI: the parse itself is C, so that `memory.c` can leave it half done.
fn parse_within(language: LanguageFn, source: &[u16], limit: usize) -> (Option<Tree>, usize) {
    count_allocations();
    let mut peak = 0;
    // SAFETY: the language is a generated parser's static tables; `source` outlives the call,
    // which reads no further than its length; the tree returned is owned by nobody else.
    let tree = unsafe {
        let language = language.into_raw()().cast();
        let tree = ffi::sb_ts_parse(
            language,
            source.as_ptr(),
            source.len(),
            CHUNK_UNITS,
            limit,
            &raw mut peak,
        );
        (!tree.is_null()).then(|| Tree::from_raw(tree))
    };
    (tree, peak)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str, times: usize) -> Vec<u16> {
        text.repeat(times).encode_utf16().collect()
    }

    /// The most one parse of `source` holds.
    fn needs(source: &[u16]) -> usize {
        let (tree, peak) = parse_within(CSHARP, source, MEMORY_LIMIT);
        assert!(tree.is_some(), "a small source");
        peak
    }

    #[test]
    fn a_parse_may_hold_its_limit_and_not_a_byte_more() {
        let source = units("a<", 1000);
        let need = needs(&source);
        assert!(parse_within(CSHARP, &source, need).0.is_some());
        assert!(parse_within(CSHARP, &source, need - 1).0.is_none());
    }

    /// Left at any allocation, from the first on, nothing stays.
    #[test]
    fn a_refused_parse_leaves_nothing_behind() {
        for source in [units("a<", 1000), units("class A { int x; }\n", 2000)] {
            let need = needs(&source);
            let before = live_blocks();
            for part in 0..200 {
                let limit = need / 200 * part;
                assert!(parse_within(CSHARP, &source, limit).0.is_none(), "{part}");
                assert_eq!(live_blocks(), before, "{part}/200");
            }
        }
    }

    /// One step of the recovery at the end of this text asks for far more than the whole parse
    /// before it, and calls nothing in between that could stop it.
    #[test]
    fn a_single_step_cannot_pass_the_limit() {
        let source = units("a<", 10_000);
        let limit = 16 << 20;
        let (tree, peak) = parse_within(CSHARP, &source, limit);
        assert!(tree.is_none());
        assert!(peak <= limit, "held {peak} bytes");
    }

    #[test]
    fn each_thread_counts_its_own_parses() {
        let small = units("class A { void M() { } }\n", 200);
        let large = units("a<", 2000);
        let limit = needs(&small) * 2;
        assert!(needs(&large) > limit);
        let expected = parse(CSHARP, &small).expect("a tree").root_node().to_sexp();
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..20 {
                        let tree = parse_within(CSHARP, &small, limit).0.expect("a tree");
                        assert_eq!(tree.root_node().to_sexp(), expected);
                    }
                });
                scope.spawn(|| {
                    for _ in 0..5 {
                        assert!(parse_within(CSHARP, &large, limit).0.is_none());
                    }
                });
            }
        });
    }
}
