//! `intelligence/csharp-deep-parser.ts`: a tokenizer and a recursive descent parser for C#.

mod ast;
mod lexer;
mod parser;
mod query;

pub use ast::*;
pub use parser::{MAX_FILE_SIZE, parse_deep};
pub use query::*;
