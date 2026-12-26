//! `src/rag/docs/doc-rag.test.ts`. The `hasVersionChanged` cases are left out with the
//! function.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::rag::docs::doc_rag_interface::{
    DOC_SOURCE_PRIORITY, DocSourceType, FrameworkDocChunk, PackageRoot, is_framework_doc_chunk,
};
use sb_contracts::rag::types::VectorSearchHit;
use sb_js::json::Value;
use sb_replay::object;
use sb_retrieval::rag::chunk_json::chunk_from_value;
use sb_retrieval::rag::docs::{
    FrameworkRerankerConfig, chunk_csharp_example, chunk_markdown, chunk_xml_docs,
    discover_package_roots, rerank_with_framework_priority,
};

const SAMPLE_MARKDOWN: &str = r#"# Installation

Install via npm:

```bash
npm install strada.core
```

## Configuration

Set up your config file:

```json
{
  "framework": "strada",
  "version": "1.0"
}
```

### Advanced Options

Enable debug mode for verbose output.

## API Reference

Use the main entry point."#;
const MARKDOWN_WITH_CODE_FENCE: &str = r#"# Usage

Here is a complete example:

```csharp
public class GameManager : MonoBehaviour
{
    private void Start()
    {
        var system = new DamageSystem();
        system.Initialize();
    }
}
```

That concludes the usage section."#;
const SAMPLE_XML_DOCS_CSHARP: &str = r#"using UnityEngine;

namespace Strada.Core.ECS
{
    /// <summary>
    /// Manages entity lifecycle including creation, destruction, and pooling.
    /// </summary>
    /// <param name="capacity">Initial pool capacity for entity recycling.</param>
    /// <returns>A configured EntityManager instance.</returns>
    public class EntityManager
    {
        private int _capacity;

        /// <summary>
        /// Creates a new entity with the specified archetype.
        /// </summary>
        /// <param name="archetype">The component archetype to apply.</param>
        /// <returns>The newly created entity ID.</returns>
        public int CreateEntity(Archetype archetype)
        {
            return 0;
        }
    }
}"#;
const CSHARP_NO_XML_DOCS: &str = r#"using UnityEngine;

namespace Game.Utils
{
    public static class MathHelper
    {
        public static float Lerp(float a, float b, float t)
        {
            return a + (b - a) * t;
        }
    }
}"#;
const SMALL_CSHARP_EXAMPLE: &str = r#"using NUnit.Framework;

[TestFixture]
public class SmallTest
{
    [Test]
    public void ItWorks()
    {
        Assert.IsTrue(true);
    }
}"#;
const LARGE_CSHARP_EXAMPLE: &str = r#"using NUnit.Framework;
using Strada.Core;

namespace Strada.Tests
{
    [TestFixture]
    public class EntityTests
    {
        private EntityManager _manager;

        [SetUp]
        public void SetUp()
        {
            _manager = new EntityManager();
        }

        [Test]
        public void CreateEntity_ReturnsValidId()
        {
            var id = _manager.CreateEntity(Archetype.Default);
            Assert.That(id, Is.GreaterThan(0));
        }

        [Test]
        public void DestroyEntity_RemovesFromPool()
        {
            var id = _manager.CreateEntity(Archetype.Default);
            _manager.DestroyEntity(id);
            Assert.IsFalse(_manager.HasEntity(id));
        }

        [TestCase(1)]
        [TestCase(5)]
        [TestCase(100)]
        public void CreateMultiple_AllValid(int count)
        {
            for (int i = 0; i < count; i++)
            {
                var id = _manager.CreateEntity(Archetype.Default);
                Assert.That(id, Is.GreaterThan(0));
            }
        }
    }
}"#;
const LARGE_CSHARP_NO_TEST_METHODS: &str = r#"using UnityEngine;
using System.Collections.Generic;

namespace Game.Rendering
{
    public class RenderPipeline
    {
        private List<RenderPass> _passes = new();
        private Camera _mainCamera;
        private RenderTexture _target;

        public void Initialize(Camera cam, RenderTexture rt)
        {
            _mainCamera = cam;
            _target = rt;
        }

        public void AddPass(RenderPass pass)
        {
            _passes.Add(pass);
        }

        public void Execute()
        {
            foreach (var pass in _passes)
            {
                pass.Render(_mainCamera, _target);
            }
        }

        public void Cleanup()
        {
            _passes.Clear();
            _target = null;
        }
    }
}"#;

fn pkg() -> PackageRoot {
    PackageRoot {
        name: "strada.core".to_owned(),
        path: "/mock/strada-core".to_owned(),
        version: "1.2.3".to_owned(),
    }
}

fn markdown(content: &str, path: &str, source: &str, max: Option<f64>) -> Vec<FrameworkDocChunk> {
    chunk_markdown(content, path, &pkg(), DocSourceType::from(source), max).unwrap()
}

fn xml(content: &str, path: &str) -> Vec<FrameworkDocChunk> {
    chunk_xml_docs(content, path, &pkg()).unwrap()
}

fn example(content: &str, path: &str) -> Vec<FrameworkDocChunk> {
    chunk_csharp_example(content, path, &pkg(), None).unwrap()
}

/// `largeCSharpExample` and `largeCSharpNoTestMethods` repeat their text past the limit.
fn large_example() -> String {
    LARGE_CSHARP_EXAMPLE.repeat(2)
}

fn title(chunk: &FrameworkDocChunk) -> Option<String> {
    chunk.body.doc.title.as_ref().map(ToString::to_string)
}

fn content(chunk: &FrameworkDocChunk) -> String {
    chunk.base.content.to_string_lossy()
}

fn kind(chunk: &FrameworkDocChunk) -> &str {
    chunk.body.doc.kind.as_str()
}

fn source(chunk: &FrameworkDocChunk) -> &str {
    chunk.body.doc_source.as_str()
}

fn titled<'a>(chunks: &'a [FrameworkDocChunk], name: &str) -> &'a FrameworkDocChunk {
    chunks
        .iter()
        .find(|c| title(c).as_deref() == Some(name))
        .unwrap()
}

fn text(s: &str) -> Value {
    s.into()
}

/// The members of `makeDocChunk`, with `overrides` over them.
fn doc_chunk(overrides: &[(&str, &str)]) -> Value {
    let mut chunk = object([
        ("id", text("doc-chunk-1")),
        ("content", text("Framework documentation content")),
        ("contentHash", text("abc123")),
        ("filePath", text("docs/README.md")),
        ("indexedAt", Value::Number(1_700_000_000_000.0)),
        ("kind", text("readme")),
        ("title", text("Getting Started")),
        ("packageName", text("strada.core")),
        ("packageVersion", text("1.0.0")),
        ("docSource", text("framework_readme")),
    ]);
    let Value::Object(members) = &mut chunk else {
        unreachable!("an object")
    };
    for (key, value) in overrides {
        members.insert(*key, text(value));
    }
    chunk
}

fn hit(score: f64, chunk: &Value) -> VectorSearchHit {
    let chunk = chunk_from_value(chunk);
    VectorSearchHit {
        id: chunk.base.id.clone(),
        chunk,
        score,
        distance_metric: None,
    }
}

fn doc_hit(score: f64, overrides: &[(&str, &str)]) -> VectorSearchHit {
    hit(score, &doc_chunk(overrides))
}

fn code_hit(score: f64, id: &str, content: &str) -> VectorSearchHit {
    let chunk = object([
        ("id", text(id)),
        ("content", text(content)),
        ("contentHash", text("xyz789")),
        ("filePath", text("Assets/Foo.cs")),
        ("indexedAt", Value::Number(1_700_000_000_000.0)),
        ("kind", text("class")),
        ("startLine", Value::Number(1.0)),
        ("endLine", Value::Number(10.0)),
        ("language", text("csharp")),
    ]);
    hit(score, &chunk)
}

fn first_id(
    query: &str,
    hits: &[VectorSearchHit],
    config: Option<FrameworkRerankerConfig>,
) -> String {
    rerank_with_framework_priority(query, hits, config)[0]
        .chunk
        .base
        .id
        .clone()
}

// ─── Doc Chunker: chunkMarkdown ──────────────────────────────────────────────

#[test]
fn splits_by_headings() {
    let chunks = markdown(SAMPLE_MARKDOWN, "docs/README.md", "framework_readme", None);

    assert!(chunks.len() >= 3);
    let titles: Vec<String> = chunks.iter().filter_map(title).collect();
    for name in ["Installation", "Configuration", "API Reference"] {
        assert!(titles.iter().any(|t| t == name), "{name}");
    }
}

#[test]
fn preserves_code_fences_within_sections() {
    let chunks = markdown(
        MARKDOWN_WITH_CODE_FENCE,
        "docs/usage.md",
        "framework_docs",
        None,
    );

    let usage = chunks
        .iter()
        .find(|c| content(c).contains("GameManager"))
        .unwrap();
    assert!(content(usage).contains("```csharp"));
    assert!(content(usage).contains("system.Initialize()"));
}

#[test]
fn splits_large_sections_by_paragraph() {
    let paragraphs: Vec<String> = (0..20)
        .map(|i| {
            format!(
                "Paragraph {i}: {}",
                "Lorem ipsum dolor sit amet. ".repeat(10)
            )
        })
        .collect();
    let md = format!("# Overview\n\n{}", paragraphs.join("\n\n"));

    let chunks = markdown(&md, "docs/large.md", "framework_docs", Some(500.0));

    assert!(chunks.len() > 1);
    for chunk in &chunks {
        assert!(chunk.base.content.len() < 1500);
    }
}

#[test]
fn assigns_correct_hierarchy() {
    let chunks = markdown(SAMPLE_MARKDOWN, "docs/README.md", "framework_readme", None);

    let advanced = titled(&chunks, "Advanced Options");
    let hierarchy: Vec<String> = advanced
        .body
        .doc
        .hierarchy
        .as_ref()
        .unwrap()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(hierarchy.len(), 3);
    assert_eq!(
        hierarchy,
        ["Installation", "Configuration", "Advanced Options"]
    );
}

#[test]
fn uses_correct_doc_source_and_chunk_kind() {
    let readme = markdown("# Hi\n\nWorld", "README.md", "framework_readme", None);
    assert_eq!(source(&readme[0]), "framework_readme");
    assert_eq!(kind(&readme[0]), "readme");

    let changelog = markdown(
        "# Changelog\n\nv1.0",
        "CHANGELOG.md",
        "framework_changelog",
        None,
    );
    assert_eq!(source(&changelog[0]), "framework_changelog");
    assert_eq!(kind(&changelog[0]), "changelog");

    let docs = markdown("# API\n\nDetails", "docs/api.md", "framework_docs", None);
    assert_eq!(source(&docs[0]), "framework_docs");
    assert_eq!(kind(&docs[0]), "markdown");
}

// ─── Doc Chunker: chunkXmlDocs ───────────────────────────────────────────────

#[test]
fn extracts_summary_param_returns() {
    let chunks = xml(SAMPLE_XML_DOCS_CSHARP, "EntityManager.cs");

    assert!(!chunks.is_empty());
    let manager = titled(&chunks, "EntityManager");
    assert!(content(manager).contains("entity lifecycle"));
    assert!(content(manager).contains("**capacity**"));
    assert!(content(manager).contains("**Returns**"));
}

#[test]
fn associates_with_following_declaration() {
    let chunks = xml(SAMPLE_XML_DOCS_CSHARP, "EntityManager.cs");

    let create = titled(&chunks, "CreateEntity");
    assert!(content(create).contains("CreateEntity"));
    assert!(content(create).contains("archetype"));
    assert_eq!(kind(create), "xml_doc");
    assert_eq!(source(create), "xml_doc_comment");
}

#[test]
fn ignores_files_without_doc_comments() {
    assert_eq!(xml(CSHARP_NO_XML_DOCS, "MathHelper.cs").len(), 0);
}

// ─── Doc Chunker: chunkCSharpExample ─────────────────────────────────────────

#[test]
fn small_file_becomes_single_chunk() {
    let chunks = example(SMALL_CSHARP_EXAMPLE, "Tests/SmallTest.cs");

    assert_eq!(chunks.len(), 1);
    assert_eq!(content(&chunks[0]), SMALL_CSHARP_EXAMPLE);
    assert_eq!(kind(&chunks[0]), "api_doc");
    assert_eq!(source(&chunks[0]), "framework_example");
    assert_eq!(title(&chunks[0]).as_deref(), Some("SmallTest"));
}

#[test]
fn splits_by_test_methods() {
    let chunks = example(&large_example(), "Tests/EntityTests.cs");

    assert!(chunks.len() > 1);
    let titles: Vec<String> = chunks.iter().filter_map(title).collect();
    assert!(titles.iter().any(|t| t == "CreateEntity_ReturnsValidId"));
    assert!(titles.iter().any(|t| t == "DestroyEntity_RemovesFromPool"));
}

#[test]
fn fallback_for_files_without_test_methods() {
    let chunks = example(
        &LARGE_CSHARP_NO_TEST_METHODS.repeat(3),
        "Examples/RenderPipeline.cs",
    );

    assert_eq!(chunks.len(), 1);
    assert_eq!(kind(&chunks[0]), "api_doc");
    assert_eq!(title(&chunks[0]).as_deref(), Some("RenderPipeline"));
}

// ─── Framework Reranker ──────────────────────────────────────────────────────

#[test]
fn framework_docs_ranked_above_code() {
    let doc = doc_hit(
        0.7,
        &[
            ("id", "doc-hit"),
            ("content", "Entity management documentation"),
            ("docSource", "framework_docs"),
        ],
    );
    let code = code_hit(0.7, "code-hit", "public class EntityManager {}");

    assert_eq!(first_id("entity management", &[code, doc], None), "doc-hit");
}

#[test]
fn readme_scored_highest() {
    let make = |id, content, source| {
        doc_hit(
            0.6,
            &[("id", id), ("content", content), ("docSource", source)],
        )
    };
    let readme = make("readme", "Framework overview and setup", "framework_readme");
    let docs = make("docs", "Framework API details", "framework_docs");
    let sample = make("example", "Framework usage example", "framework_example");

    assert_eq!(
        first_id("framework", &[sample, docs, readme], None),
        "readme"
    );
}

#[test]
fn keyword_matching_boosts_relevant_results() {
    let relevant = doc_hit(
        0.5,
        &[
            ("id", "relevant"),
            (
                "content",
                "ECS entity component system architecture overview",
            ),
            ("docSource", "framework_docs"),
        ],
    );
    let irrelevant = doc_hit(
        0.8,
        &[
            ("id", "irrelevant"),
            ("content", "Unrelated rendering pipeline setup instructions"),
            ("docSource", "framework_docs"),
        ],
    );

    assert_eq!(
        first_id("entity component system", &[irrelevant, relevant], None),
        "relevant"
    );
}

#[test]
fn structural_matching_boosts_title_matches() {
    let make = |id, title| {
        doc_hit(
            0.6,
            &[
                ("id", id),
                ("content", "Some content about systems"),
                ("title", title),
                ("docSource", "framework_docs"),
                ("kind", "markdown"),
            ],
        )
    };
    let matching = make("title-match", "EntityManager API");
    let other = make("no-title", "Unrelated Section");

    assert_eq!(first_id("entity", &[other, matching], None), "title-match");
}

#[test]
fn respects_custom_config_weights() {
    let high_vector = doc_hit(
        0.9,
        &[
            ("id", "high-vec"),
            ("content", "Unrelated content here"),
            ("docSource", "project_docs"),
        ],
    );
    let keyword = doc_hit(
        0.2,
        &[
            ("id", "keyword-match"),
            ("content", "damage health combat system"),
            ("docSource", "project_docs"),
        ],
    );

    // All the weight on keywords.
    let config = FrameworkRerankerConfig {
        vector_weight: 0.0,
        keyword_weight: 1.0,
        structural_weight: 0.0,
        source_boost_weight: 0.0,
        recency_weight: 0.0,
    };

    assert_eq!(
        first_id(
            "damage health combat",
            &[high_vector, keyword],
            Some(config)
        ),
        "keyword-match"
    );
}

// ─── Version Tagger ──────────────────────────────────────────────────────────

#[test]
fn finds_installed_packages() {
    let deps = StradaDepsStatus {
        core_installed: true,
        core_path: Some("/mock/strada-core".into()),
        modules_installed: true,
        modules_path: Some("/mock/strada-modules".into()),
        mcp_installed: true,
        mcp_path: Some("/mock/strada-mcp".to_owned()),
        mcp_version: text("2.0.0"),
        ..StradaDepsStatus::default()
    };

    // The paths are not on disk, so a version that is read falls back to "0.0.0".
    let roots = discover_package_roots(&deps);

    assert_eq!(roots.len(), 3);
    let names: Vec<&str> = roots.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["strada.core", "strada.modules", "strada.mcp"]);
    assert_eq!(roots[0].path, "/mock/strada-core");
    assert_eq!(roots[1].path, "/mock/strada-modules");
    assert_eq!(roots[2].path, "/mock/strada-mcp");
    assert_eq!(roots[2].version, "2.0.0");
}

#[test]
fn skips_uninstalled_packages() {
    let deps = StradaDepsStatus {
        core_installed: true,
        core_path: Some("/mock/strada-core".into()),
        mcp_version: Value::Null,
        ..StradaDepsStatus::default()
    };

    let roots = discover_package_roots(&deps);

    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].name, "strada.core");
}

// ─── Doc RAG Interface ───────────────────────────────────────────────────────

#[test]
fn returns_true_for_framework_doc_chunks() {
    assert!(is_framework_doc_chunk(&doc_chunk(&[])));
}

#[test]
fn returns_false_for_plain_objects() {
    let empty = object([]);
    for value in [
        empty,
        Value::Null,
        Value::Undefined,
        text("string"),
        Value::Number(42.0),
    ] {
        assert!(!is_framework_doc_chunk(&value), "{value:?}");
    }
}

#[test]
fn returns_false_for_objects_missing_required_fields() {
    let package = object([("packageName", text("foo"))]);
    assert!(!is_framework_doc_chunk(&package));
    let source = object([("docSource", text("framework_readme"))]);
    assert!(!is_framework_doc_chunk(&source));
}

#[test]
fn returns_true_for_objects_with_both_required_fields() {
    let both = object([
        ("packageName", text("foo")),
        ("docSource", text("framework_docs")),
    ]);
    assert!(is_framework_doc_chunk(&both));
}

fn priority(source: &str) -> f64 {
    let source = DocSourceType::from(source);
    let found = DOC_SOURCE_PRIORITY.iter().find(|(of, _)| *of == source);
    found.unwrap().1
}

#[test]
fn framework_readme_is_highest_1_0() {
    assert_eq!(priority("framework_readme").to_bits(), 1.0_f64.to_bits());
}

#[test]
fn all_doc_source_types_have_defined_priority() {
    for source in [
        "framework_readme",
        "framework_changelog",
        "framework_docs",
        "xml_doc_comment",
        "framework_example",
        "api_summary",
        "project_readme",
        "project_docs",
    ] {
        let value = priority(source);
        assert!(value > 0.0, "{source}");
        assert!(value <= 1.0, "{source}");
    }
}

#[test]
fn framework_sources_outrank_project_sources() {
    assert!(priority("framework_readme") > priority("project_readme"));
    assert!(priority("framework_docs") > priority("project_docs"));
}

#[test]
fn priorities_are_in_expected_descending_order() {
    let order = [
        "framework_readme",
        "framework_docs",
        "api_summary",
        "xml_doc_comment",
        "framework_example",
        "framework_changelog",
    ];
    for pair in order.windows(2) {
        assert!(priority(pair[0]) >= priority(pair[1]), "{pair:?}");
    }
}
