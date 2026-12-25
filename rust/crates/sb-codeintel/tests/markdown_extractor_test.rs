//! `vault/symbol-extractor/markdown-extractor.test.ts`.

#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_codeintel::vault::symbol_extractor::markdown_extractor::MarkdownSymbolExtractor;
use sb_contracts::vault::symbol_extractor::symbol_extractor_interface::*;
use sb_js::json::{self, Value};

fn extract_at(content: &str, path: &str) -> ExtractOutput {
    let input = ExtractInput {
        path: path.to_owned(),
        content: content.into(),
        lang: ExtractLang::Markdown,
    };
    let got = sb_rt::run(async move {
        MarkdownSymbolExtractor
            .extract(input)
            .await
            .map(Rc::new)
            .ok()
    });
    Rc::into_inner(got.unwrap().unwrap()).unwrap()
}

fn extract(content: &str) -> ExtractOutput {
    extract_at(content, "Notes/x.md")
}

fn frontmatter(content: &str) -> String {
    let found = extract(content).frontmatter.unwrap();
    json::stringify(&Value::Object(found)).unwrap()
}

#[test]
fn parses_frontmatter_with_lf_line_endings() {
    assert_eq!(
        frontmatter("---\ntitle: Hello\ntag: a\n---\n\n# Body"),
        r#"{"title":"Hello","tag":"a"}"#
    );
}

#[test]
fn parses_frontmatter_with_crlf_line_endings() {
    assert_eq!(
        frontmatter("---\r\ntitle: Hello\r\ntag: a\r\n---\r\n\r\n# Body"),
        r#"{"title":"Hello","tag":"a"}"#
    );
}
