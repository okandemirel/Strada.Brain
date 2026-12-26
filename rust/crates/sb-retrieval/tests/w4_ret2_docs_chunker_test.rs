//! `src/rag/docs/doc-chunker.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use sb_contracts::rag::docs::doc_rag_interface::{DocSourceType, FrameworkDocChunk, PackageRoot};
use sb_retrieval::rag::docs::{chunk_csharp_example, chunk_markdown, chunk_xml_docs};

fn test_pkg() -> PackageRoot {
    PackageRoot {
        name: "strada.core".to_owned(),
        path: "/projects/strada-core".to_owned(),
        version: "1.0.0".to_owned(),
    }
}

fn markdown(content: &str, path: &str, source: &str) -> Vec<FrameworkDocChunk> {
    chunk_markdown(
        content,
        path,
        &test_pkg(),
        DocSourceType::from(source),
        None,
    )
    .unwrap()
}

fn xml(content: &str, path: &str) -> Vec<FrameworkDocChunk> {
    chunk_xml_docs(content, path, &test_pkg()).unwrap()
}

fn example(content: &str, path: &str, max: Option<f64>) -> Vec<FrameworkDocChunk> {
    chunk_csharp_example(content, path, &test_pkg(), max).unwrap()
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

fn hierarchy(chunk: &FrameworkDocChunk) -> Vec<String> {
    let names = chunk.body.doc.hierarchy.as_ref().unwrap();
    names.iter().map(ToString::to_string).collect()
}

fn ids(chunks: &[FrameworkDocChunk]) -> Vec<String> {
    chunks.iter().map(|c| c.base.id.clone()).collect()
}

// ─── chunkMarkdown ───────────────────────────────────────────────────────────

#[test]
fn chunks_a_simple_markdown_document_by_headings() {
    let md = "# Introduction
This is the intro paragraph.

## Getting Started
Follow these steps to get started.

## API Reference
The API is described here.";

    let chunks = markdown(md, "README.md", "framework_readme");

    assert_eq!(chunks.len(), 3);
    assert_eq!(title(&chunks[0]).as_deref(), Some("Introduction"));
    assert!(content(&chunks[0]).contains("intro paragraph"));
    assert_eq!(title(&chunks[1]).as_deref(), Some("Getting Started"));
    assert_eq!(title(&chunks[2]).as_deref(), Some("API Reference"));
}

#[test]
fn sets_correct_kind_based_on_doc_source() {
    let md = "# Title\nContent here.";

    let readme = markdown(md, "README.md", "framework_readme");
    assert_eq!(kind(&readme[0]), "readme");

    let changelog = markdown(md, "CHANGELOG.md", "framework_changelog");
    assert_eq!(kind(&changelog[0]), "changelog");

    let docs = markdown(md, "docs/api.md", "framework_docs");
    assert_eq!(kind(&docs[0]), "markdown");
}

#[test]
fn sets_package_name_and_package_version_on_each_chunk() {
    let chunks = markdown("# Hello\nWorld.", "test.md", "framework_docs");

    assert!(!chunks.is_empty());
    for chunk in &chunks {
        assert_eq!(chunk.body.package_name, "strada.core");
        assert_eq!(chunk.body.package_version, "1.0.0");
    }
}

#[test]
fn tracks_heading_hierarchy() {
    let md = "# Root
Root content.

## Section A
Section A content.

### Subsection A1
Deep content.";

    let chunks = markdown(md, "test.md", "framework_docs");

    let deep = chunks
        .iter()
        .find(|c| title(c).as_deref() == Some("Subsection A1"))
        .unwrap();
    assert_eq!(hierarchy(deep), ["Root", "Section A", "Subsection A1"]);
    let section = deep.body.doc.section.as_ref().map(ToString::to_string);
    assert_eq!(section.as_deref(), Some("Section A"));
}

#[test]
fn splits_large_sections_into_multiple_chunks_by_paragraph() {
    let para = "A".repeat(600);
    let md = format!("# Big Section\n{para}\n\n{para}\n\n{para}\n\n{para}");

    // A small maxChunkChars forces splitting.
    let chunks = chunk_markdown(
        &md,
        "big.md",
        &test_pkg(),
        DocSourceType::from("framework_docs"),
        Some(800.0),
    )
    .unwrap();

    assert!(chunks.len() > 1);
    for chunk in &chunks {
        assert!(chunk.base.content.len() <= 800 + 200);
    }
}

#[test]
fn chunk_markdown_returns_empty_array_for_empty_input() {
    assert_eq!(markdown("", "empty.md", "framework_docs").len(), 0);
}

#[test]
fn returns_empty_array_for_whitespace_only_input() {
    let chunks = markdown("   \n\n  \t\n", "blank.md", "framework_docs");
    assert_eq!(chunks.len(), 0);
}

#[test]
fn handles_content_before_any_heading() {
    let md = "Some preamble text without a heading.

# First Heading
Content after heading.";

    let chunks = markdown(md, "test.md", "framework_docs");

    assert!(chunks.iter().any(|c| content(c).contains("preamble")));
}

#[test]
fn chunk_markdown_generates_deterministic_chunk_ids() {
    let md = "# Test\nContent.";
    let first = markdown(md, "file.md", "framework_docs");
    let second = markdown(md, "file.md", "framework_docs");

    assert_eq!(ids(&first), ids(&second));
}

#[test]
fn generates_different_ids_for_different_file_paths() {
    let md = "# Test\nContent.";
    let a = markdown(md, "a.md", "framework_docs");
    let b = markdown(md, "b.md", "framework_docs");

    assert_ne!(a[0].base.id, b[0].base.id);
}

#[test]
fn sets_doc_source_on_every_chunk() {
    let chunks = markdown("# Title\nBody.", "test.md", "framework_example");

    assert!(!chunks.is_empty());
    for chunk in &chunks {
        assert_eq!(chunk.body.doc_source.as_str(), "framework_example");
    }
}

#[test]
fn handles_h4_headings_correctly() {
    let md = "# Root
## Section
### Subsection
#### Deep Point
Deep content here.";

    let chunks = markdown(md, "test.md", "framework_docs");
    let deep = chunks
        .iter()
        .find(|c| title(c).as_deref() == Some("Deep Point"))
        .unwrap();
    assert_eq!(
        hierarchy(deep),
        ["Root", "Section", "Subsection", "Deep Point"]
    );
}

// ─── chunkXmlDocs ────────────────────────────────────────────────────────────

#[test]
fn extracts_xml_doc_comments_with_symbol_names() {
    let cs = "using UnityEngine;

/// <summary>
/// Manages the player health and damage system.
/// </summary>
public class HealthManager : MonoBehaviour
{
}";

    let chunks = xml(cs, "HealthManager.cs");

    assert_eq!(chunks.len(), 1);
    assert_eq!(title(&chunks[0]).as_deref(), Some("HealthManager"));
    assert!(content(&chunks[0]).contains("HealthManager"));
    assert!(content(&chunks[0]).contains("Manages the player health"));
    assert_eq!(kind(&chunks[0]), "xml_doc");
}

#[test]
fn handles_param_and_returns_tags() {
    let cs = r#"
/// <summary>
/// Applies damage to the target entity.
/// </summary>
/// <param name="amount">The damage amount</param>
/// <param name="type">The damage type</param>
/// <returns>Whether the target died</returns>
public bool ApplyDamage(float amount, DamageType type)
{
    return false;
}"#;

    let chunks = xml(cs, "Combat.cs");

    assert_eq!(chunks.len(), 1);
    assert!(content(&chunks[0]).contains("**amount**"));
    assert!(content(&chunks[0]).contains("**type**"));
    assert!(content(&chunks[0]).contains("**Returns**"));
}

#[test]
fn handles_see_cref_references() {
    let cs = r#"
/// <summary>
/// See <see cref="HealthManager"/> for details.
/// </summary>
public class DamageSystem
{
}"#;

    let chunks = xml(cs, "DamageSystem.cs");

    assert_eq!(chunks.len(), 1);
    assert!(content(&chunks[0]).contains("`HealthManager`"));
}

#[test]
fn skips_very_short_doc_comments_10_chars() {
    let cs = "
/// <summary>
/// Hi
/// </summary>
public class Tiny
{
}";

    assert_eq!(xml(cs, "Tiny.cs").len(), 0);
}

#[test]
fn returns_empty_array_for_a_file_without_xml_docs() {
    let cs = "using System;

public class NoDocs
{
    public void Foo() {}
}";

    assert_eq!(xml(cs, "NoDocs.cs").len(), 0);
}

#[test]
fn chunk_xml_docs_returns_empty_array_for_empty_input() {
    assert_eq!(xml("", "empty.cs").len(), 0);
}

#[test]
fn extracts_multiple_doc_comments_from_a_single_file() {
    let cs = "
/// <summary>
/// First class description with enough content to pass threshold.
/// </summary>
public class FirstClass
{
}

/// <summary>
/// Second class description with enough content to pass threshold.
/// </summary>
public class SecondClass
{
}";

    let chunks = xml(cs, "Multi.cs");
    assert_eq!(chunks.len(), 2);
    assert_eq!(title(&chunks[0]).as_deref(), Some("FirstClass"));
    assert_eq!(title(&chunks[1]).as_deref(), Some("SecondClass"));
}

#[test]
fn sets_package_metadata_on_xml_doc_chunks() {
    let cs = "
/// <summary>
/// A documented class with sufficient description for indexing.
/// </summary>
public class Documented
{
}";

    let chunks = xml(cs, "Doc.cs");

    assert_eq!(chunks[0].body.package_name, "strada.core");
    assert_eq!(chunks[0].body.package_version, "1.0.0");
    assert_eq!(chunks[0].body.doc_source.as_str(), "xml_doc_comment");
}

// ─── chunkCSharpExample ──────────────────────────────────────────────────────

#[test]
fn returns_a_single_chunk_for_small_files() {
    let cs = "using NUnit.Framework;

[Test]
public void TestAdd()
{
    Assert.AreEqual(2, 1 + 1);
}";

    let chunks = example(cs, "Tests/AddTest.cs", None);

    assert_eq!(chunks.len(), 1);
    assert_eq!(kind(&chunks[0]), "api_doc");
    assert_eq!(title(&chunks[0]).as_deref(), Some("AddTest"));
    assert_eq!(chunks[0].body.doc_source.as_str(), "framework_example");
}

#[test]
fn splits_large_files_by_test_methods() {
    let methods: Vec<String> = (0..10)
        .map(|i| {
            format!(
                "
    [Test]
    public void TestMethod{i}()
    {{
        // Method body with enough content to make the file large
        var result = SomeService.Process({i});
        Assert.IsNotNull(result);
        Assert.AreEqual({i}, result.Value);
        // More assertions to pad content
        Assert.IsTrue(result.IsValid);
        Assert.IsFalse(result.HasError);
    }}"
            )
        })
        .collect();
    let cs = format!(
        "using NUnit.Framework;\n\npublic class LargeTestSuite\n{{\n{}\n}}",
        methods.join("\n")
    );

    let chunks = example(&cs, "Tests/LargeTestSuite.cs", Some(200.0));

    assert!(chunks.len() > 1);
    for chunk in &chunks {
        assert_eq!(chunk.body.doc_source.as_str(), "framework_example");
        assert_eq!(kind(chunk), "api_doc");
    }
}

#[test]
fn falls_back_to_single_truncated_chunk_when_no_test_methods_found_in_large_file() {
    let long = "// No test methods\n".repeat(200);

    let chunks = example(&long, "Tests/NoTests.cs", Some(100.0));

    assert_eq!(chunks.len(), 1);
    assert!(chunks[0].base.content.len() <= 100);
    assert_eq!(title(&chunks[0]).as_deref(), Some("NoTests"));
}

#[test]
fn returns_empty_array_for_empty_input_treated_as_small_file() {
    let chunks = example("", "Tests/Empty.cs", None);

    assert_eq!(chunks.len(), 1);
    assert_eq!(content(&chunks[0]), "");
}

#[test]
fn extracts_method_names_as_chunk_titles() {
    let cs = "using NUnit.Framework;

public class Suite
{
    [Test]
    public void ShouldCalculateDamage()
    {
        var dmg = DamageCalc.Calculate(10, 0.5f);
        Assert.AreEqual(5, dmg);
    }

    [TestCase(1)]
    public void ShouldHandleEdgeCase(int val)
    {
        Assert.IsTrue(val > 0);
    }
}";

    // A small maxChunkChars forces the split.
    let chunks = example(cs, "Tests/Suite.cs", Some(50.0));

    let titles: Vec<String> = chunks.iter().filter_map(title).collect();
    assert!(titles.iter().any(|t| t == "ShouldCalculateDamage"));
    assert!(titles.iter().any(|t| t == "ShouldHandleEdgeCase"));
}

#[test]
fn handles_unity_test_attribute() {
    let cs = "using NUnit.Framework;
using UnityEngine.TestTools;

public class UnityTests
{
    [UnityTest]
    public System.Collections.IEnumerator TestCoroutine()
    {
        yield return null;
        Assert.IsTrue(true);
        // Pad the content to make it larger than maxChunkChars
        // More padding content for size
    }
}";

    assert!(!example(cs, "Tests/Unity.cs", Some(50.0)).is_empty());
}

#[test]
fn sets_package_metadata_on_chunks() {
    let chunks = example("// simple test file", "Tests/Meta.cs", None);

    assert_eq!(chunks[0].body.package_name, "strada.core");
    assert_eq!(chunks[0].body.package_version, "1.0.0");
}

#[test]
fn chunk_csharp_example_generates_deterministic_chunk_ids() {
    let cs = "// test content";
    let first = example(cs, "Tests/Det.cs", None);
    let second = example(cs, "Tests/Det.cs", None);

    assert_eq!(ids(&first), ids(&second));
}
