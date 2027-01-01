//! `src/vault/symbol-extractor/tree-sitter-loader.test.ts`. The original counts the `delete()`
//! of each parser and tree; here ownership frees them, and `sb_grammars::live_blocks` counts
//! what tree-sitter still holds for this thread, parsers and trees alike.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_codeintel::vault::symbol_extractor::index::get_extractor_for;
use sb_contracts::vault::symbol_extractor::symbol_extractor_interface::{
    ExtractInput, ExtractLang,
};
use sb_contracts::vault::vault_interface::VaultFileLang;
use sb_grammars::{TYPESCRIPT, live_blocks, parse};

/// The names of the symbols, and the blocks held after the extraction less those before.
fn extract(
    file_lang: VaultFileLang,
    lang: ExtractLang,
    path: &str,
    content: &str,
) -> (Vec<String>, isize) {
    let input = ExtractInput {
        path: path.to_owned(),
        content: content.into(),
        lang,
    };
    let extractor = get_extractor_for(&file_lang).unwrap();
    let before = live_blocks();
    let names: Rc<RefCell<Vec<String>>> = Rc::default();
    let seen = names.clone();
    sb_rt::run(async move {
        let out = extractor.extract(input).await.unwrap();
        *seen.borrow_mut() = out.symbols.iter().map(|s| s.name.clone()).collect();
    })
    .unwrap();
    (names.take(), live_blocks() - before)
}

/// A tree that is held shows in the count, so a count that returns is a measure.
fn a_held_tree_is_counted() {
    let before = live_blocks();
    let tree = parse(
        TYPESCRIPT,
        &"const a = 1;".encode_utf16().collect::<Vec<_>>(),
    )
    .unwrap();
    assert!(live_blocks() > before);
    drop(tree);
}

#[test]
fn type_script_extraction_deletes_its_parser_and_tree() {
    a_held_tree_is_counted();
    let (names, held) = extract(
        VaultFileLang::Typescript,
        ExtractLang::Typescript,
        "src/a.ts",
        "export class A { run(): void {} }",
    );
    assert!(names.iter().any(|n| n == "A"), "{names:?}");
    assert_eq!(held, 0);
}

#[test]
fn c_sharp_extraction_deletes_its_parser_and_tree_even_when_the_result_is_empty() {
    a_held_tree_is_counted();
    for (path, content) in [("Assets/A.cs", "public class A { }"), ("Assets/B.cs", "")] {
        let (_, held) = extract(VaultFileLang::Csharp, ExtractLang::Csharp, path, content);
        assert_eq!(held, 0, "{path}");
    }
}
