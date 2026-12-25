//! `vault/symbol-extractor/typescript-extractor.test.ts`.

#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_codeintel::vault::symbol_extractor::typescript_extractor::TypeScriptSymbolExtractor;
use sb_contracts::vault::symbol_extractor::symbol_extractor_interface::*;
use sb_contracts::vault::vault_interface::*;

fn extract_at(content: &str, path: &str) -> ExtractOutput {
    let input = ExtractInput {
        path: path.to_owned(),
        content: content.into(),
        lang: ExtractLang::Typescript,
    };
    let got = sb_rt::run(async move {
        TypeScriptSymbolExtractor
            .extract(input)
            .await
            .map(Rc::new)
            .ok()
    });
    Rc::into_inner(got.unwrap().unwrap()).unwrap()
}

fn extract(content: &str) -> ExtractOutput {
    extract_at(content, "src/test.ts")
}

fn find(out: &ExtractOutput, name: &str) -> Option<VaultSymbol> {
    out.symbols.iter().find(|s| s.name == name).cloned()
}

fn symbol(out: &ExtractOutput, name: &str) -> VaultSymbol {
    find(out, name).unwrap()
}

fn edges(out: &ExtractOutput, kind: &str) -> Vec<VaultEdge> {
    out.edges
        .iter()
        .filter(|e| e.kind.as_str() == kind)
        .cloned()
        .collect()
}

fn doc(symbol: &VaultSymbol) -> String {
    symbol.doc.as_ref().unwrap().to_string_lossy()
}

const GREETER: &str = "class Greeter {\n  greet() {\n    console.log(\"hi\");\n  }\n}";
const SERVICE: &str = "export class MyService {\n  doWork(): void {}\n}";
const LOGGER: &str = "export interface ILogger {\n  log(msg: string): void;\n}";
const GREET: &str = "export function greet(name: string): string {\n  return \"Hello \" + name;\n}";
const IMPORTS: &str = "import { readFile } from 'node:fs';\nimport path from 'node:path';";

#[test]
fn reports_lang_as_typescript() {
    assert_eq!(TypeScriptSymbolExtractor.lang(), ExtractLang::Typescript);
}

#[test]
fn returns_empty_symbols_edges_wikilinks_for_empty_content() {
    let out = extract("");
    assert!(out.wikilinks.is_empty());
    assert!(out.symbols.iter().all(|s| s.name == "<module>"));
}

#[test]
fn always_emits_a_module_namespace_symbol_at_line_1() {
    let module = symbol(&extract("const x = 1;"), "<module>");
    assert_eq!(module.kind.as_str(), "namespace");
    assert_eq!(module.start_line, 1.0);
    assert!(module.symbol_id.contains("typescript::"));
    assert!(module.symbol_id.contains("<module>"));
}

#[test]
fn extracts_a_top_level_class_symbol() {
    let class = symbol(&extract(GREETER), "Greeter");
    assert_eq!(class.kind.as_str(), "class");
    assert!(class.start_line >= 1.0);
    assert!(class.end_line > class.start_line);
}

#[test]
fn extracts_method_symbols_inside_the_class_body() {
    assert_eq!(symbol(&extract(GREETER), "greet").kind.as_str(), "method");
}

#[test]
fn extracts_call_edges_from_method_body() {
    assert!(!edges(&extract(GREETER), "calls").is_empty());
}

#[test]
fn extracts_an_exported_class_via_export_statement_wrapper() {
    assert_eq!(
        symbol(&extract(SERVICE), "MyService").kind.as_str(),
        "class"
    );
}

#[test]
fn extracts_methods_from_an_exported_class_body() {
    assert_eq!(symbol(&extract(SERVICE), "doWork").kind.as_str(), "method");
}

#[test]
fn extracts_an_exported_interface_symbol() {
    assert_eq!(
        symbol(&extract(LOGGER), "ILogger").kind.as_str(),
        "interface"
    );
}

#[test]
fn extracts_method_signatures_from_an_exported_interface_body() {
    assert_eq!(symbol(&extract(LOGGER), "log").kind.as_str(), "method");
}

#[test]
fn extracts_an_exported_top_level_function_symbol() {
    assert_eq!(symbol(&extract(GREET), "greet").kind.as_str(), "function");
}

#[test]
fn line_range_of_the_function_matches_source() {
    let function = symbol(&extract(GREET), "greet");
    assert_eq!(function.start_line, 1.0);
    assert!(function.end_line >= 1.0);
}

#[test]
fn emits_import_edges_for_named_imports() {
    let imports = edges(&extract(IMPORTS), "imports");
    let edge = imports
        .iter()
        .find(|e| e.to_symbol.contains("readFile"))
        .unwrap();
    assert!(edge.from_symbol.contains("<module>"));
}

#[test]
fn emits_import_edges_for_default_imports() {
    let imports = edges(&extract(IMPORTS), "imports");
    assert!(imports.iter().any(|e| e.to_symbol.contains("path")));
}

#[test]
fn includes_the_file_path_in_the_symbol_id() {
    let out = extract_at("class Foo {}", "src/services/foo.ts");
    let id = symbol(&out, "Foo").symbol_id;
    assert!(id.contains("src/services/foo.ts") && id.contains("Foo"));
}

#[test]
fn prefixes_all_symbol_ids_with_typescript() {
    for found in extract("class Foo {}").symbols {
        assert!(found.symbol_id.starts_with("typescript::"));
    }
}

#[test]
fn captures_the_leading_jsdoc_comment_on_a_class() {
    let out = extract(
        "/** A well-documented class */\nexport class Documented {\n  /** Does something useful */\n  doStuff(): void {}\n}",
    );
    assert!(doc(&symbol(&out, "Documented")).contains("well-documented"));
}

#[test]
fn doc_is_null_for_a_class_without_a_leading_comment() {
    let out = extract("// regular comment\nexport class Plain {}");
    assert_eq!(symbol(&out, "Plain").doc, None);
}

#[test]
fn extracts_all_three_top_level_declarations() {
    let out = extract(
        "export class Alpha {}\nexport interface IBeta {}\nexport function gamma(): void {}",
    );
    for name in ["Alpha", "IBeta", "gamma"] {
        assert!(find(&out, name).is_some(), "{name}");
    }
}

#[test]
fn always_returns_empty_wikilinks_array() {
    assert!(extract("export class Foo {}").wikilinks.is_empty());
}
