//! `tests/vault/symbol-extractor.{csharp,loader,markdown,typescript}.test.ts` and
//! `framework-types-compat.test.ts`.

#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_codeintel::intelligence::framework::framework_types::FrameworkApiSnapshot;
use sb_codeintel::vault::symbol_extractor::index::get_extractor_for;
use sb_contracts::vault::symbol_extractor::symbol_extractor_interface::{
    ExtractInput, ExtractLang, ExtractOutput,
};
use sb_contracts::vault::vault_interface::{EdgeKind, SymbolKind, VaultFileLang};
use sb_grammars::{CSHARP, TYPESCRIPT, parse};
use sb_js::JsString;
use sb_js::json::Value;

/// A file of `tests/fixtures/{unity-mini,ts-mini}`, as copied.
fn fixture(rel: &str) -> String {
    let at = format!(
        "{}/../../fixtures/sb-retrieval/W10-VLT1/{rel}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(at).unwrap()
}

fn extract(lang: VaultFileLang, path: &str, content: &str) -> ExtractOutput {
    let input = ExtractInput {
        path: path.to_owned(),
        content: content.into(),
        lang: match lang {
            VaultFileLang::Csharp => ExtractLang::Csharp,
            VaultFileLang::Markdown => ExtractLang::Markdown,
            _ => ExtractLang::Typescript,
        },
    };
    let extractor = get_extractor_for(&lang).unwrap();
    let got = sb_rt::run(async move { extractor.extract(input).await.map(Rc::new).ok() });
    Rc::into_inner(got.unwrap().unwrap()).unwrap()
}

fn names(out: &ExtractOutput) -> Vec<String> {
    out.symbols.iter().map(|s| s.name.clone()).collect()
}

fn kind_of(out: &ExtractOutput, name: &str) -> SymbolKind {
    let found = out.symbols.iter().find(|s| s.name == name).unwrap();
    found.kind.clone()
}

fn targets(out: &ExtractOutput, kind: &EdgeKind) -> Vec<String> {
    out.edges
        .iter()
        .filter(|e| e.kind == *kind)
        .map(|e| e.to_symbol.clone())
        .collect()
}

// -- symbol-extractor.csharp.test.ts --------------------------------------------------------------

fn csharp(file: &str) -> ExtractOutput {
    let path = format!("Assets/Scripts/{file}");
    extract(
        VaultFileLang::Csharp,
        &path,
        &fixture(&format!("unity-mini/{path}")),
    )
}

#[test]
fn extracts_namespace_class_and_method_symbols_of_player() {
    let out = csharp("Player.cs");
    for name in ["Game", "Player", "Move"] {
        assert!(names(&out).iter().any(|n| n == name), "{name}");
    }
    let player = out.symbols.iter().find(|s| s.name == "Player").unwrap();
    assert_eq!(player.kind, SymbolKind::Class);
    let doc = player.doc.as_ref().unwrap().to_string_lossy();
    assert!(doc.contains("Top-level player entity"), "{doc}");
}

#[test]
fn extracts_the_controller_to_player_move_call() {
    let calls = targets(&csharp("Controller.cs"), &EdgeKind::Calls);
    assert!(calls.iter().any(|t| t.ends_with("Move")));
}

#[test]
fn extracts_the_inheritance_of_controller() {
    let inherits = targets(&csharp("Controller.cs"), &EdgeKind::Inherits);
    assert!(inherits.iter().any(|t| t.ends_with("MonoBehaviour")));
}

// -- symbol-extractor.loader.test.ts --------------------------------------------------------------
// The port's parser is made and dropped inside one `sb_grammars::parse` call.

#[test]
fn loads_the_typescript_grammar() {
    let units = JsString::from("const x = 1;");
    let tree = parse(TYPESCRIPT, units.units()).unwrap();
    assert_eq!(tree.root_node().kind(), "program");
}

#[test]
fn loads_the_csharp_grammar() {
    let units = JsString::from("class A {}");
    let tree = parse(CSHARP, units.units()).unwrap();
    assert_eq!(tree.root_node().kind(), "compilation_unit");
}

#[test]
fn each_parse_has_a_parser_of_its_own() {
    let (a, b) = (JsString::from("const a = 1;"), JsString::from("const b ="));
    let first = parse(TYPESCRIPT, a.units()).unwrap();
    let broken = parse(TYPESCRIPT, b.units()).unwrap();
    let again = parse(TYPESCRIPT, a.units()).unwrap();
    assert!(broken.root_node().has_error());
    assert_eq!(first.root_node().kind(), "program");
    assert_eq!(
        first.root_node().to_sexp(),
        again.root_node().to_sexp()
    );
}

// -- symbol-extractor.markdown.test.ts ------------------------------------------------------------

fn markdown(path: &str, content: &str) -> ExtractOutput {
    extract(VaultFileLang::Markdown, path, content)
}

fn links(out: &ExtractOutput) -> Vec<String> {
    let mut targets: Vec<String> = out.wikilinks.iter().map(|w| w.target.clone()).collect();
    targets.sort();
    targets
}

fn tags(out: &ExtractOutput) -> Vec<String> {
    let mut tags = out.tags.clone().unwrap();
    tags.sort();
    tags
}

#[test]
fn creates_a_note_symbol_and_extracts_wikilinks() {
    let out = markdown(
        "decisions/a.md",
        "# Heading\n\nSee [[target]] and [[other.md]].",
    );
    assert_eq!(out.symbols.len(), 1);
    assert_eq!(out.symbols[0].kind, SymbolKind::Note);
    assert_eq!(links(&out), ["other.md", "target"]);
    assert!(out.wikilinks.iter().all(|w| !w.resolved));
}

#[test]
fn ignores_code_fenced_wikilinks() {
    let out = markdown("a.md", "outside [[real]]\n```\n[[fake]]\n```");
    assert_eq!(links(&out), ["real"]);
}

#[test]
fn extracts_yaml_frontmatter() {
    let out = markdown(
        "a.md",
        "---\ntitle: Test Note\ntags: ai,ml\nstatus: draft\n---\n\n# Content",
    );
    let found = out.frontmatter.unwrap();
    let value = |key: &str| {
        let value = found.get(key).and_then(Value::as_str);
        value.map(JsString::to_string_lossy)
    };
    assert_eq!(value("title").as_deref(), Some("Test Note"));
    assert_eq!(value("status").as_deref(), Some("draft"));
}

#[test]
fn extracts_inline_tags() {
    let out = markdown(
        "a.md",
        "# Heading\n\nThis is about #ai and #machine-learning.\n\nAlso #devops.",
    );
    assert_eq!(tags(&out), ["#ai", "#devops", "#machine-learning"]);
}

#[test]
fn ignores_tags_inside_code_fences() {
    let out = markdown("a.md", "outside #real\n```\n#fake\n```");
    assert_eq!(tags(&out), ["#real"]);
}

#[test]
fn get_extractor_for_gives_one_per_language() {
    for lang in [
        VaultFileLang::Typescript,
        VaultFileLang::Csharp,
        VaultFileLang::Markdown,
    ] {
        assert!(get_extractor_for(&lang).is_some(), "{lang:?}");
    }
    assert!(get_extractor_for(&VaultFileLang::Json).is_none());
}

// -- symbol-extractor.typescript.test.ts ----------------------------------------------------------

fn typescript(file: &str) -> ExtractOutput {
    extract(
        VaultFileLang::Typescript,
        file,
        &fixture(&format!("ts-mini/src/{file}")),
    )
}

#[test]
fn extracts_classes_methods_and_functions_of_a() {
    let out = typescript("a.ts");
    assert_eq!(kind_of(&out, "Alpha"), SymbolKind::Class);
    assert_eq!(kind_of(&out, "topLevel"), SymbolKind::Function);
    assert_eq!(kind_of(&out, "greet"), SymbolKind::Method);
}

#[test]
fn extracts_import_and_call_edges_of_b() {
    let out = typescript("b.ts");
    let imports = targets(&out, &EdgeKind::Imports);
    assert!(imports.iter().any(|t| t.contains("Alpha")));
    let calls = targets(&out, &EdgeKind::Calls);
    assert!(calls.iter().any(|t| t.ends_with("greet")));
}

// -- framework-types-compat.test.ts ---------------------------------------------------------------
// Both cases check types alone. `FrameworkPackageId` is the field's `String`; the port has no
// `LegacyFrameworkPackageId`, whose three values are strings like any other.

#[test]
fn a_package_id_is_any_string() {
    let typed: fn(&FrameworkApiSnapshot) -> &String = |s| &s.package_id;
    let _ = typed;
}
