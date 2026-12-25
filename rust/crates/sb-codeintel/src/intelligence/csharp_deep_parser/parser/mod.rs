mod file;
mod members;
mod skip;
mod type_ref;
mod types;

pub use file::{MAX_FILE_SIZE, parse_deep};

use sb_js::DepthGuard;

use super::lexer::Cursor;

/// The recursions of the parser, each as deep as Node's stack holds it.
struct Depths {
    classes: DepthGuard,
    structs: DepthGuard,
    namespaces: DepthGuard,
    refs: DepthGuard,
    tuples: DepthGuard,
}

impl Default for Depths {
    fn default() -> Self {
        Self {
            classes: DepthGuard::new(3069),
            structs: DepthGuard::new(2718),
            namespaces: DepthGuard::new(3750),
            refs: DepthGuard::new(7031),
            tuples: DepthGuard::new(6250),
        }
    }
}

struct Parser {
    tokens: Cursor,
    depth: Depths,
}
