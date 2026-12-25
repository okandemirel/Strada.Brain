//! `rag/docs/*`: framework documentation, chunked, indexed apart from the code, and merged with
//! it at search time.

pub mod doc_chunker;
pub mod framework_reranker;
pub mod version_tagger;

mod chunk_members;

pub use doc_chunker::{chunk_csharp_example, chunk_markdown, chunk_xml_docs};
pub use framework_reranker::{
    DEFAULT_FRAMEWORK_RERANKER_CONFIG, FrameworkRerankerConfig, rerank_with_framework_priority,
};
pub use sb_contracts::rag::docs::doc_rag_interface::*;
pub use version_tagger::{discover_package_roots, read_package_version};
