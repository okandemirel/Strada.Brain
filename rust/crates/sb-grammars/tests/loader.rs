//! The tests of `tree-sitter-loader.test.ts`: an extraction deletes its parser and its tree. What
//! the extractors find in the tree is for `sb-codeintel`.

use sb_grammars::{CSHARP, TYPESCRIPT, live_blocks, parse};

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[test]
fn typescript_extraction_deletes_its_parser_and_tree() {
    let before = live_blocks();
    let tree = parse(TYPESCRIPT, &units("export class A { run(): void {} }")).expect("a tree");
    assert!(!tree.root_node().has_error());
    assert!(live_blocks() > before, "the count sees the tree");
    drop(tree);
    assert_eq!(live_blocks(), before);
}

#[test]
fn csharp_extraction_deletes_its_parser_and_tree_even_when_the_result_is_empty() {
    let before = live_blocks();
    for source in ["public class A { }", ""] {
        drop(parse(CSHARP, &units(source)).expect("a tree"));
        assert_eq!(live_blocks(), before, "after {source:?}");
    }
}
