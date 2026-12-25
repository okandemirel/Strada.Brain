//! `intelligence/framework/framework-extractor-factory.ts`.

use sb_js::JsError;
use sb_rt::yield_now;

use super::framework_extractor_csharp::CSharpFrameworkExtractor;
use super::framework_extractor_mcp::McpFrameworkExtractor;
use super::framework_types::{FrameworkApiSnapshot, FrameworkPackageConfig};

/// The extractor of a package.
#[derive(Clone, Debug)]
pub enum FrameworkExtractor {
    CSharp(CSharpFrameworkExtractor),
    Mcp(McpFrameworkExtractor),
}

impl FrameworkExtractor {
    pub async fn extract(self) -> Result<FrameworkApiSnapshot, JsError> {
        match self {
            Self::CSharp(e) => e.extract().await,
            Self::Mcp(e) => e.extract().await,
        }
    }
}

/// The extractor for a package config. The original imports its class when first asked.
pub async fn create_extractor(
    source_path: String,
    package_config: FrameworkPackageConfig,
    source_origin: String,
) -> FrameworkExtractor {
    yield_now().await;
    if package_config.source_language == "csharp" {
        FrameworkExtractor::CSharp(CSharpFrameworkExtractor::new(
            source_path,
            package_config,
            source_origin,
        ))
    } else {
        FrameworkExtractor::Mcp(McpFrameworkExtractor::new(
            source_path,
            package_config,
            source_origin,
        ))
    }
}
