pub mod csharp_extractor;
pub mod index;
mod loader;
pub mod markdown_extractor;
pub mod typescript_extractor;

pub use loader::{Source, with_csharp_tree};
/// The node type of the trees `with_csharp_tree` hands out.
pub use tree_sitter::Node;
