//! Framework documentation indexing at boot (`core/bootstrap-docrag.ts`).

use sb_js::json::Value;
use sb_log::{Meta, logger::Logger};
use sb_rt::Task;

/// What the indexing needs of the DocRAG pipeline. Each method is a promise; its `Err` is the
/// message of the error that was thrown.
pub trait DocIndexingPipeline<P> {
    fn initialize(&self) -> Task<Result<(), String>>;
    fn index_package(&self, pkg: &P) -> Task<Result<(), String>>;
}

/// `pkg.name`.
pub trait NamedPackage {
    fn name(&self) -> &str;
}

/// Which packages were indexed and which were not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocIndexing {
    pub indexed: Vec<String>,
    pub failed: Vec<String>,
}

fn joined(names: &[String]) -> Value {
    let text = names.join(", ");
    Value::from(if text.is_empty() {
        "none".to_owned()
    } else {
        text
    })
}

pub async fn index_framework_docs<P: NamedPackage>(
    doc_pipeline: &dyn DocIndexingPipeline<P>,
    package_roots: &[P],
    logger: &'static Logger,
) -> DocIndexing {
    let mut out = DocIndexing::default();
    if let Err(error) = doc_pipeline.initialize().await {
        let meta: Meta = [("error", Value::from(error))].into_iter().collect();
        let _ = logger.warn(
            "DocRAG store could not be initialized; framework docs stay unindexed",
            Some(meta),
        );
        out.failed = package_roots.iter().map(|p| p.name().to_owned()).collect();
        return out;
    }
    for pkg in package_roots {
        match doc_pipeline.index_package(pkg).await {
            Ok(()) => out.indexed.push(pkg.name().to_owned()),
            Err(error) => {
                out.failed.push(pkg.name().to_owned());
                let meta: Meta = [
                    ("package", Value::from(pkg.name())),
                    ("error", Value::from(error)),
                ]
                .into_iter()
                .collect();
                let _ = logger.warn("DocRAG indexing failed for a package", Some(meta));
            }
        }
    }
    let meta: Meta = [
        ("indexed", joined(&out.indexed)),
        ("failed", joined(&out.failed)),
    ]
    .into_iter()
    .collect();
    let _ = logger.info("Framework documentation indexed", Some(meta));
    out
}
