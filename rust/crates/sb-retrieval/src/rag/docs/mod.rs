//! `rag/docs/*`: framework documentation, chunked, indexed apart from the code, and merged with
//! it at search time.

pub mod composite_rag_pipeline;
pub mod doc_chunker;
pub mod doc_rag_pipeline;
pub mod framework_reranker;
pub mod version_tagger;

pub(crate) mod chunk_members;

pub use composite_rag_pipeline::CompositeRAGPipeline;
pub use doc_chunker::{chunk_csharp_example, chunk_markdown, chunk_xml_docs};
pub use doc_rag_pipeline::DocRAGPipeline;
pub use framework_reranker::{
    DEFAULT_FRAMEWORK_RERANKER_CONFIG, FrameworkRerankerConfig, rerank_with_framework_priority,
};
pub use sb_contracts::rag::docs::doc_rag_interface::*;
pub use version_tagger::{discover_package_roots, read_package_version};
